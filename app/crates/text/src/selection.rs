//! The selection: two positions in a document of rows, kept apart from what is
//! painted, and the text and HTML between them.

use crate::block::{Params, Variant};
use crate::doc::{BLOCK_GAP, DocLayout};
use crate::select;
use crate::view::ProseState;
use gpui::{
    App, Bounds, FocusHandle, Global, Pixels, Point, ShapedLine, SharedString, WeakEntity, Window,
    WindowId, px,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Weak};
use text_md::escape_html;
use theme::ActiveTheme as _;
use unicode_segmentation::UnicodeSegmentation;

/// Names a row for as long as its text is part of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextId(pub u64);

/// The text of a row that selection must reach whether or not it is painted.
#[derive(Clone, Debug)]
pub enum Row {
    /// A reply or note, copied as its markdown reads.
    Markdown { source: SharedString, files: bool },
    /// A message as a person typed it.
    Typed { source: SharedString, files: bool },
    /// Code, a diff or a step's output, drawn with [`paint_line`].
    Text(SharedString),
    /// Words drawn with [`paint_line`] that copy as a paragraph.
    Prose(SharedString),
    /// A quoted passage, a line break and the note on it, drawn with
    /// [`paint_line`]. `passage` is the passage's length in bytes.
    Quote { text: SharedString, passage: usize },
}

/// Where a row stands. Rows of one scope select together, in `order`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    pub scope: u32,
    pub order: u64,
    /// Offered to [`selection_anchor`] for quoting.
    pub quotable: bool,
}

struct Fixed {
    place: Place,
    row: Row,
    laid: Option<Arc<DocLayout>>,
}

/// A position: a row, one of its blocks, a byte offset in the block's text.
#[derive(Clone)]
pub(crate) struct Pos {
    pub row: TextId,
    /// `usize::MAX` stands for the end of the row, whatever it holds.
    pub block: usize,
    pub offset: usize,
    /// The block's text when the position was taken.
    pub seen: Arc<str>,
}

impl Pos {
    pub fn end(row: TextId) -> Pos {
        Pos {
            row,
            block: usize::MAX,
            offset: 0,
            seen: "".into(),
        }
    }

    pub fn start(row: TextId) -> Pos {
        Pos {
            row,
            block: 0,
            offset: 0,
            seen: "".into(),
        }
    }
}

struct Selection {
    window: WindowId,
    scope: u32,
    anchor: Pos,
    focus: Pos,
}

/// The first and last lines of a selection, in the window.
pub(crate) type Lines = (Bounds<Pixels>, Bounds<Pixels>);

pub(crate) enum HitKind {
    Prose {
        /// Weak, since an area that stops being painted keeps its last hits.
        layout: Weak<DocLayout>,
        scroll: HashMap<(usize, usize), f32>,
    },
    Line {
        offset: usize,
        line: Box<ShapedLine>,
        text: SharedString,
    },
}

/// Something painted that a pointer can select in.
pub(crate) struct Hit {
    pub row: TextId,
    /// What of it shows.
    pub bounds: Bounds<Pixels>,
    pub origin: Point<Pixels>,
    pub kind: HitKind,
}

#[derive(Default)]
pub(crate) struct AreaState {
    pub hits: Vec<Hit>,
    pub painting: Vec<Hit>,
    pub lines: Option<Lines>,
    painting_lines: Option<Lines>,
    /// Set while the button is down on a selection begun here.
    pub dragging: bool,
    pub(crate) pointer: gpui::Point<gpui::Pixels>,
    /// The word or line a double or triple click took, and the click count.
    pub unit: Option<(Pos, Pos, usize)>,
    pub focus: Option<FocusHandle>,
}

#[derive(Default)]
pub(crate) struct Store {
    states: HashMap<gpui::EntityId, WeakEntity<ProseState>>,
    fixed: HashMap<TextId, Fixed>,
    documents: HashMap<u32, Vec<TextId>>,
    selection: Option<Selection>,
    /// Row positions of the selection's scope, made once a frame when needed.
    index: Option<(u32, Arc<HashMap<TextId, usize>>)>,
    pub areas: HashMap<(WindowId, u32), AreaState>,
    /// The areas now painting, innermost last.
    pub current: Vec<(WindowId, u32)>,
}

impl Global for Store {}

pub(crate) fn store(cx: &mut App) -> &mut Store {
    cx.default_global::<Store>()
}

pub(crate) fn register(state: WeakEntity<ProseState>, cx: &mut App) {
    let id = state.entity_id();
    store(cx).states.insert(id, state);
}

pub(crate) fn release(entity: gpui::EntityId, cx: &mut App) {
    let store = store(cx);
    store.states.remove(&entity);
    store.index = None;
}

/// Adds or replaces a row that may never be painted. A [`ProseState`] given the
/// same id stands for it while it lives.
pub fn set_row(cx: &mut App, id: TextId, place: Place, row: Row) {
    let store = store(cx);
    store.fixed.insert(
        id,
        Fixed {
            place,
            row,
            laid: None,
        },
    );
    store.index = None;
}

/// Takes a row out. A selection ending in it is dropped.
pub fn remove_row(cx: &mut App, id: TextId) {
    let store = store(cx);
    store.fixed.remove(&id);
    store.index = None;
    if store
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor.row == id || s.focus.row == id)
    {
        store.selection = None;
    }
}

/// Says which rows of a scope show, in order, leaving out folded ones. Without
/// it every row of the scope takes part, by its order.
pub fn set_document(cx: &mut App, scope: u32, ids: Vec<TextId>) {
    let store = store(cx);
    store.documents.insert(scope, ids);
    store.index = None;
}

#[derive(Clone)]
struct Member {
    state: Option<WeakEntity<ProseState>>,
    order: u64,
    quotable: bool,
    scope: u32,
}

fn members(cx: &mut App) -> HashMap<TextId, Member> {
    let states: Vec<WeakEntity<ProseState>> = store(cx).states.values().cloned().collect();
    let mut out: HashMap<TextId, Member> = store(cx)
        .fixed
        .iter()
        .map(|(id, f)| {
            let p = f.place;
            (
                *id,
                Member {
                    state: None,
                    order: p.order,
                    quotable: p.quotable,
                    scope: p.scope,
                },
            )
        })
        .collect();
    for weak in states {
        let Some(state) = weak.upgrade() else {
            continue;
        };
        let s = state.read(cx);
        out.insert(
            s.id(&state),
            Member {
                state: Some(weak),
                order: s.order(),
                quotable: s.quotable(),
                scope: s.scope(),
            },
        );
    }
    out
}

/// The rows of a scope in document order.
fn ordered(cx: &mut App, scope: u32) -> Vec<TextId> {
    let members = members(cx);
    if let Some(ids) = store(cx).documents.get(&scope) {
        return ids
            .iter()
            .filter(|id| members.contains_key(id))
            .copied()
            .collect();
    }
    let mut ids: Vec<(u64, TextId)> = members
        .iter()
        .filter(|(_, m)| m.scope == scope)
        .map(|(id, m)| (m.order, *id))
        .collect();
    ids.sort();
    ids.into_iter().map(|(_, id)| id).collect()
}

fn index(cx: &mut App, scope: u32) -> Arc<HashMap<TextId, usize>> {
    if let Some((held, index)) = &store(cx).index
        && *held == scope
    {
        return index.clone();
    }
    let index: Arc<HashMap<TextId, usize>> = Arc::new(
        ordered(cx, scope)
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect(),
    );
    store(cx).index = Some((scope, index.clone()));
    index
}

/// A row's text as selection and copy read it.
#[derive(Clone)]
pub(crate) enum Doc {
    Laid(Arc<DocLayout>),
    Text(SharedString, Flat),
}

/// What a row of unlaid text is, which decides its HTML.
#[derive(Clone, Copy)]
pub(crate) enum Flat {
    Code,
    Prose,
    Quote(usize),
}

fn flat(row: &Row) -> Option<(SharedString, Flat)> {
    match row {
        Row::Text(text) => Some((text.clone(), Flat::Code)),
        Row::Prose(text) => Some((text.clone(), Flat::Prose)),
        Row::Quote { text, passage } => Some((text.clone(), Flat::Quote(*passage))),
        Row::Markdown { .. } | Row::Typed { .. } => None,
    }
}

fn flat_html(text: &str, form: Flat, range: Range<usize>) -> String {
    let part = |r: Range<usize>| {
        escape_html(&text[text.floor_char_boundary(r.start)..text.floor_char_boundary(r.end)])
    };
    let paragraph = |r| format!("<p style=\"white-space:pre-wrap\">{}</p>", part(r));
    match form {
        Flat::Code => format!("<pre><code>{}</code></pre>", part(range)),
        Flat::Prose => paragraph(range),
        Flat::Quote(passage) => {
            let mut html = String::new();
            if range.start < passage {
                let quoted = paragraph(range.start..range.end.min(passage));
                html = format!("<blockquote>{quoted}</blockquote>");
            }
            // The note starts after the line break that ends the passage.
            let note = range.start.max(passage + 1)..range.end;
            if !note.is_empty() {
                html.push_str(&paragraph(note));
            }
            html
        }
    }
}

impl Doc {
    fn len(&self) -> usize {
        match self {
            Doc::Laid(l) => l.text_len,
            Doc::Text(t, _) => t.len(),
        }
    }

    fn block(&self, block: usize) -> Option<(usize, &str)> {
        match self {
            Doc::Laid(l) => l
                .blocks
                .get(block)
                .map(|b| (b.start, b.layout.text.as_str())),
            Doc::Text(t, _) => (block == 0).then_some((0, t.as_ref())),
        }
    }

    fn offset(&self, at: &Pos) -> usize {
        if at.block == usize::MAX {
            return self.len();
        }
        self.block(at.block).map_or(self.len(), |(start, text)| {
            start + text.floor_char_boundary(at.offset)
        })
    }

    /// Whether the text a position ends is still what it was. `before` is set
    /// for the position the selection starts at, whose text follows it.
    fn holds(&self, at: &Pos, before: bool) -> bool {
        if at.block == usize::MAX || at.seen.is_empty() {
            return true;
        }
        let Some((_, now)) = self.block(at.block) else {
            return false;
        };
        if before {
            now.starts_with(at.seen.as_ref())
        } else {
            now.get(..at.offset)
                .is_some_and(|head| at.seen.get(..at.offset) == Some(head))
        }
    }

    fn slice(&self, range: Range<usize>) -> (String, String) {
        match self {
            Doc::Laid(layout) => select::copy_of(layout, range),
            Doc::Text(text, form) => {
                let part = text
                    [text.floor_char_boundary(range.start)..text.floor_char_boundary(range.end)]
                    .to_string();
                (part, flat_html(text, *form, range))
            }
        }
    }
}

/// The whole text of a row, laid out now if nothing has yet.
fn doc(cx: &mut App, id: TextId, member: &Member) -> Option<Doc> {
    let params = |cx: &App, variant| Params {
        width: 772.0,
        zoom: 1.0,
        mono: cx.theme().mono(),
        variant,
    };
    if let Some(state) = member.state.as_ref().and_then(WeakEntity::upgrade) {
        let held = state.read(cx);
        if let Some(layout) = held.complete_layout() {
            return Some(Doc::Laid(layout));
        }
        let (source, markdown, files) = held.content();
        let params = params(cx, Variant::Reply);
        let system = cx.text_system().clone();
        let layout = if markdown {
            crate::prepare(&system, &source, files, params, None)
        } else {
            crate::prepare_plain(&system, &source, files, params)
        };
        return Some(Doc::Laid(Arc::new(layout)));
    }
    let fixed = store(cx).fixed.get(&id)?;
    if let Some(layout) = &fixed.laid {
        return Some(Doc::Laid(layout.clone()));
    }
    let row = fixed.row.clone();
    let system = cx.text_system().clone();
    let layout = match &row {
        Row::Text(_) | Row::Prose(_) | Row::Quote { .. } => {
            return flat(&row).map(|(text, form)| Doc::Text(text, form));
        }
        Row::Markdown { source, files } => {
            crate::prepare(&system, source, *files, params(cx, Variant::Reply), None)
        }
        Row::Typed { source, files } => {
            crate::prepare_plain(&system, source, *files, params(cx, Variant::Message))
        }
    };
    let layout = Arc::new(layout);
    if let Some(fixed) = store(cx).fixed.get_mut(&id) {
        fixed.laid = Some(layout.clone());
    }
    Some(Doc::Laid(layout))
}

/// A row's place in the document and a position in it.
type End = (usize, Pos);

/// The ends of the selection in document order, with their rows' places.
fn ends(cx: &mut App, window: WindowId) -> Option<(u32, End, End)> {
    let selection = store(cx)
        .selection
        .as_ref()
        .filter(|s| s.window == window)?;
    let (scope, anchor, focus) = (
        selection.scope,
        selection.anchor.clone(),
        selection.focus.clone(),
    );
    let index = index(cx, scope);
    let (Some(&a), Some(&f)) = (index.get(&anchor.row), index.get(&focus.row)) else {
        return None;
    };
    let forward = (a, anchor.block, anchor.offset) <= (f, focus.block, focus.offset);
    Some(if forward {
        (scope, (a, anchor), (f, focus))
    } else {
        (scope, (f, focus), (a, anchor))
    })
}

/// What of a painted row is selected, as offsets into `doc`.
pub(crate) fn range_in(cx: &mut App, window: WindowId, row: TextId, doc: &Doc) -> Range<usize> {
    if store(cx).selection.is_none() {
        return 0..0;
    }
    let Some((scope, first, last)) = ends(cx, window) else {
        return 0..0;
    };
    let Some(&i) = index(cx, scope).get(&row) else {
        return 0..0;
    };
    if i < first.0 || i > last.0 {
        return 0..0;
    }
    // A row still being revealed is shorter than what was seen of it.
    // Not asked of plain text rows: a whole file is too long to compare for
    // every line, and copying checks them.
    let changed = |at: &Pos| {
        matches!(doc, Doc::Laid(_))
            && at.block != usize::MAX
            && doc.block(at.block).is_some_and(|(_, now)| {
                !now.starts_with(at.seen.as_ref()) && !at.seen.starts_with(now)
            })
    };
    if (i == first.0 && changed(&first.1)) || (i == last.0 && changed(&last.1)) {
        store(cx).selection = None;
        return 0..0;
    }
    let from = if i == first.0 {
        doc.offset(&first.1)
    } else {
        0
    };
    let to = if i == last.0 {
        doc.offset(&last.1)
    } else {
        doc.len()
    };
    from..to.max(from)
}

/// Each selected row's text and HTML, or `None` when an end no longer holds,
/// which drops the selection.
fn parts(cx: &mut App, window: WindowId) -> Option<Vec<(bool, String, String)>> {
    store(cx).index = None;
    let (scope, first, last) = ends(cx, window)?;
    let ids = ordered(cx, scope);
    let members = members(cx);
    let mut out = Vec::new();
    for (i, id) in ids.iter().enumerate().take(last.0 + 1).skip(first.0) {
        let member = members.get(id)?;
        let doc = doc(cx, *id, member)?;
        if (i == first.0 && !doc.holds(&first.1, true))
            || (i == last.0 && !doc.holds(&last.1, false))
        {
            store(cx).selection = None;
            return None;
        }
        let from = if i == first.0 {
            doc.offset(&first.1)
        } else {
            0
        };
        let to = if i == last.0 {
            doc.offset(&last.1)
        } else {
            doc.len()
        };
        if to > from {
            let (plain, html) = doc.slice(from..to);
            out.push((member.quotable, plain, html));
        }
    }
    Some(out)
}

/// What is selected, as plain text and as HTML.
pub fn selection(window: &mut Window, cx: &mut App) -> Option<(String, String)> {
    let parts = parts(cx, window.window_handle().window_id())?;
    if parts.is_empty() {
        return None;
    }
    let plain: Vec<&str> = parts.iter().map(|p| p.1.as_str()).collect();
    Some((
        plain.join(BLOCK_GAP),
        parts.iter().map(|p| p.2.as_str()).collect(),
    ))
}

/// A selection, for a control shown beside it.
pub struct Selected {
    /// Empty when more than one row is selected.
    pub text: String,
    /// The first and last selected lines that were painted, in the window.
    pub first: Bounds<Pixels>,
    pub last: Bounds<Pixels>,
    /// How many rows the selection takes in.
    pub replies: usize,
}

/// The selection, when it takes in a quotable row and shows on screen.
pub fn selection_anchor(window: &mut Window, cx: &mut App) -> Option<Selected> {
    let id = window.window_handle().window_id();
    store(cx).selection.as_ref().filter(|s| s.window == id)?;
    store(cx).index = None;
    let (scope, first, last) = ends(cx, id)?;
    let lines = store(cx).areas.get(&(id, scope))?.lines?;
    let rows = last.0 - first.0 + 1;
    let (quotable, text, replies) = if rows == 1 {
        let parts = parts(cx, id)?;
        let part = parts.first()?;
        (part.0, part.1.clone(), 1)
    } else {
        // Counted without laying the rows out, which select all would make long.
        let ids = ordered(cx, scope);
        let members = members(cx);
        let quotable = ids[first.0..=last.0]
            .iter()
            .any(|id| members.get(id).is_some_and(|m| m.quotable));
        (quotable, String::new(), rows)
    };
    quotable.then_some(Selected {
        text,
        first: lines.0,
        last: lines.1,
        replies,
    })
}

/// Whether the focused element is neither in the selection's area nor around it.
pub(crate) fn focus_elsewhere(window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let store = store(cx);
    let area = store
        .selection
        .as_ref()
        .filter(|s| s.window == id)
        .and_then(|s| store.areas.get(&(id, s.scope))?.focus.clone());
    let (Some(area), Some(focused)) = (area, window.focused(cx)) else {
        return false;
    };
    !area.contains(&focused, window) && !focused.contains(&area, window)
}

/// Drops the selection.
pub fn clear_selection(window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let store = store(cx);
    if store.selection.as_ref().is_some_and(|s| s.window == id) {
        store.selection = None;
        window.refresh();
    }
}

/// Selects every row of a scope.
pub fn select_all(window: &mut Window, cx: &mut App, scope: u32) {
    let ids = ordered(cx, scope);
    let (Some(&first), Some(&last)) = (ids.first(), ids.last()) else {
        return;
    };
    set(window, cx, scope, Pos::start(first), Pos::end(last));
}

pub(crate) fn set(window: &mut Window, cx: &mut App, scope: u32, anchor: Pos, focus: Pos) {
    let id = window.window_handle().window_id();
    let store = store(cx);
    store.selection = Some(Selection {
        window: id,
        scope,
        anchor,
        focus,
    });
    store.index = None;
    window.refresh();
}

pub(crate) fn current(cx: &mut App, window: WindowId) -> Option<(Pos, Pos, u32)> {
    let s = store(cx)
        .selection
        .as_ref()
        .filter(|s| s.window == window)?;
    Some((s.anchor.clone(), s.focus.clone(), s.scope))
}

/// Whether anything is selected, as against a caret left by a click.
pub(crate) fn has_range(cx: &mut App, window: WindowId) -> bool {
    current(cx, window)
        .is_some_and(|(a, f, _)| (a.row, a.block, a.offset) != (f.row, f.block, f.offset))
}

pub(crate) fn order_of(cx: &mut App, scope: u32, a: &Pos, b: &Pos) -> bool {
    let index = index(cx, scope);
    let key = |p: &Pos| (index.get(&p.row).copied(), p.block, p.offset);
    key(a) <= key(b)
}

/// Adds what was just painted to the area now painting.
pub(crate) fn painted(cx: &mut App, window: WindowId, hit: impl FnOnce() -> Hit) {
    let store = store(cx);
    if let Some(&key) = store.current.last().filter(|k| k.0 == window)
        && let Some(area) = store.areas.get_mut(&key)
    {
        area.painting.push(hit());
    }
}

/// Grows the first and last selected lines of the area painting by one quad.
pub(crate) fn painted_selection(cx: &mut App, window: WindowId, quad: Bounds<Pixels>) {
    let store = store(cx);
    let Some(&key) = store.current.last().filter(|k| k.0 == window) else {
        return;
    };
    let Some(area) = store.areas.get_mut(&key) else {
        return;
    };
    let join = |line: Bounds<Pixels>| {
        if (line.top() - quad.top()).abs() < px(1.0) {
            line.union(&quad)
        } else {
            line
        }
    };
    area.painting_lines = Some(match area.painting_lines {
        None => (quad, quad),
        Some((first, last)) => (
            if quad.top() < first.top() - px(1.0) {
                quad
            } else {
                join(first)
            },
            if quad.top() > last.top() + px(1.0) {
                quad
            } else {
                join(last)
            },
        ),
    });
}

/// Moves what one frame painted in an area to where events read it.
pub(crate) fn finish_frame(area: &mut AreaState) {
    area.hits = std::mem::take(&mut area.painting);
    area.lines = area.painting_lines.take();
}

pub(crate) fn begin_frame(cx: &mut App) {
    store(cx).index = None;
}

/// The position nearest a point of the window, among what an area painted.
pub(crate) fn pos_at(cx: &mut App, key: (WindowId, u32), at: Point<Pixels>) -> Option<Pos> {
    let area = store(cx).areas.get(&key)?;
    let apart = |v: Pixels, a: Pixels, b: Pixels| (a - v).max(v - b).max(px(0.0));
    let hit = area.hits.iter().min_by(|a, b| {
        let key = |h: &Hit| {
            let b = h.bounds;
            (
                apart(at.y, b.top(), b.bottom()),
                apart(at.x, b.left(), b.right()),
            )
        };
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    Some(match &hit.kind {
        HitKind::Prose { layout, scroll } => {
            let layout = layout.upgrade()?;
            let index = select::index_at(&layout, at - hit.origin, scroll);
            let block = layout
                .blocks
                .partition_point(|b| b.start <= index)
                .saturating_sub(1);
            let Some(placed) = layout.blocks.get(block) else {
                return Some(Pos::start(hit.row));
            };
            let text = &placed.layout.text;
            Pos {
                row: hit.row,
                block,
                offset: text.floor_char_boundary(index - placed.start),
                seen: text.as_str().into(),
            }
        }
        HitKind::Line { offset, line, text } => {
            let local = if at.y < hit.bounds.top() {
                0
            } else if at.y > hit.bounds.bottom() {
                line.len
            } else {
                line.closest_index_for_x(at.x - hit.origin.x)
            };
            Pos {
                row: hit.row,
                block: 0,
                offset: text.floor_char_boundary(offset + local),
                seen: text.as_ref().into(),
            }
        }
    })
}

/// The ends of the word (two clicks) or line (three) around a position.
pub(crate) fn unit_around(at: &Pos, clicks: usize) -> (Pos, Pos) {
    let text = at.seen.as_ref();
    let here = text.floor_char_boundary(at.offset);
    let range = if clicks == 2 {
        text.split_word_bound_indices()
            .find(|(start, word)| here < start + word.len())
            .map_or(here..here, |(start, word)| start..start + word.len())
    } else {
        let start = text[..here].rfind('\n').map_or(0, |n| n + 1);
        start..text[here..].find('\n').map_or(text.len(), |n| here + n)
    };
    (
        Pos {
            offset: range.start,
            ..at.clone()
        },
        Pos {
            offset: range.end,
            ..at.clone()
        },
    )
}

/// Makes a line of a text, prose or quote row selectable and paints its
/// selection. `offset` is where the line starts in the row's text. Call it
/// inside [`crate::area`], after the line's background and before its glyphs.
pub fn paint_line(
    id: TextId,
    offset: usize,
    line: &ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let window_id = window.window_handle().window_id();
    let Some((text, form)) = store(cx).fixed.get(&id).and_then(|f| flat(&f.row)) else {
        return;
    };
    // An empty line still takes a pointer across its whole row.
    let bounds = Bounds::new(origin, gpui::size(line.width.max(px(1.0)), height))
        .intersect(&window.content_mask().bounds);
    painted(cx, window_id, || Hit {
        row: id,
        bounds,
        origin,
        kind: HitKind::Line {
            offset,
            line: Box::new(line.clone()),
            text: text.clone(),
        },
    });
    let range = range_in(cx, window_id, id, &Doc::Text(text, form));
    let (a, b) = (range.start.max(offset), range.end.min(offset + line.len));
    if a >= b {
        return;
    }
    let x0 = line.x_for_index(a - offset);
    let x1 = line.x_for_index(b - offset);
    let quad = Bounds::new(
        Point::new(origin.x + x0, origin.y),
        gpui::size(x1 - x0, height),
    );
    let color = crate::style::selection_color(cx.theme().is_dark());
    window.paint_quad(gpui::fill(quad, color));
    painted_selection(cx, window_id, quad);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_copies_as_its_passage_and_note() {
        let text = "a<b\nnote";
        let p = |s| format!("<p style=\"white-space:pre-wrap\">{s}</p>");
        let quote = |s| format!("<blockquote>{}</blockquote>", p(s));
        let html = |range| flat_html(text, Flat::Quote(3), range);
        assert_eq!(html(0..8), quote("a&lt;b") + &p("note"));
        assert_eq!(html(1..3), quote("&lt;b"));
        assert_eq!(html(0..4), quote("a&lt;b"));
        assert_eq!(html(5..8), p("ote"));
        assert_eq!(flat_html(text, Flat::Prose, 0..1), p("a"));
    }
}
