//! The element that shows a reply: paint, selection, streaming, copy buttons
//! and sideways scrolling.

use crate::block::{Defer, Params, Variant};
use crate::display::{Action, Icon, Item, Rect, Run};
use crate::doc::DocLayout;
use crate::select;
use crate::selection::{self, Doc, Hit, HitKind, TextId};
use crate::stream::{Fade, Reveal};
use crate::style::{Ink, selection_color};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, ClipboardItem, ContentMask, Context,
    CursorStyle, DispatchPhase, Element, ElementId, Entity, FocusHandle, GlobalElementId,
    HitboxBehavior, Hsla, InspectorElementId, KeyboardButton, LayoutId, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Style, Task,
    TransformationMatrix, Window, div, fill, point, px, quad, size,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use text_md::{Block, Options};
use theme::{ActiveTheme as _, Tokens};

const COPIED: Duration = Duration::from_millis(1500);
/// Sources longer than this are laid out off the main thread.
const INLINE_LIMIT: usize = 2_000;

/// The text of one reply and everything about how it is being shown.
pub struct ProseState {
    source: SharedString,
    markdown: bool,
    files: bool,
    variant: Variant,
    order: u64,
    reveal: Reveal,
    fade: Fade,
    /// Text that streamed in has yet to finish fading.
    fading: bool,
    layout: Option<Arc<DocLayout>>,
    /// The source length `layout` was made from.
    laid: usize,
    pending: Option<Task<()>>,
    /// The work readying the grammars of code shown plain.
    colouring: Option<Task<()>>,
    /// That work is done and `layout` still shows the code plain.
    recolour: bool,
    /// The source has grown live, so its code is highlighted off this thread.
    streamed: bool,
    /// Bumped whenever an earlier layout stops being wanted.
    generation: u64,
    scroll: HashMap<(usize, usize), f32>,
    copied: Option<(usize, usize, Instant)>,
    /// The focus handle of each link and copy button shown, by block and place in it.
    stops: HashMap<(usize, usize), FocusHandle>,
    /// Its row, when the caller names one.
    named: Option<TextId>,
    scope: u32,
    quotable: bool,
    waking: Option<Task<()>>,
}

impl ProseState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        selection::register(cx.entity().downgrade(), cx);
        let id = cx.entity_id();
        cx.on_release(move |_, cx| selection::release(id, cx))
            .detach();
        ProseState {
            source: SharedString::default(),
            markdown: true,
            files: true,
            variant: Variant::Reply,
            order: 0,
            reveal: Reveal::new("", false, Instant::now()),
            fade: Fade::default(),
            fading: false,
            layout: None,
            laid: usize::MAX,
            pending: None,
            colouring: None,
            recolour: false,
            streamed: false,
            generation: 0,
            scroll: HashMap::new(),
            copied: None,
            stops: HashMap::new(),
            named: None,
            scope: 0,
            quotable: false,
            waking: None,
        }
    }

    /// Where this reply comes among the others, for selection across them.
    pub fn set_order(&mut self, order: u64) {
        self.order = order;
    }

    pub(crate) fn order(&self) -> u64 {
        self.order
    }

    /// Names the row this reply is, as given to [`crate::set_row`].
    pub fn set_id(&mut self, id: TextId) {
        self.named = Some(id);
    }

    /// The row this reply is. Unnamed, it has one of its own.
    pub(crate) fn id(&self, entity: &Entity<ProseState>) -> TextId {
        self.named.unwrap_or(own_id(entity.entity_id()))
    }

    /// Rows select together only within a scope, that of their [`crate::area`].
    pub fn set_scope(&mut self, scope: u32) {
        self.scope = scope;
    }

    pub(crate) fn scope(&self) -> u32 {
        self.scope
    }

    /// The source, whether it is markdown, and whether it links files.
    pub(crate) fn content(&self) -> (SharedString, bool, bool) {
        (self.source.clone(), self.markdown, self.files)
    }

    /// The layout, when it covers the whole source.
    pub(crate) fn complete_layout(&self) -> Option<Arc<DocLayout>> {
        self.layout
            .clone()
            .filter(|_| self.laid == self.source.len())
    }

    pub fn set_variant(&mut self, variant: Variant) {
        self.variant = variant;
        self.invalidate();
    }

    /// False draws file names as text rather than links.
    pub fn set_files(&mut self, files: bool) {
        self.files = files;
        self.invalidate();
    }

    /// Lets [`crate::selection_anchor`] offer a selection here for quoting.
    pub fn set_quotable(&mut self, quotable: bool) {
        self.quotable = quotable;
    }

    pub(crate) fn quotable(&self) -> bool {
        self.quotable
    }

    /// Shows the source as typed, with `@` file mentions as links while files
    /// are on.
    pub fn set_plain(&mut self) {
        self.markdown = false;
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.layout = None;
        self.laid = usize::MAX;
        self.generation += 1;
        self.pending = None;
    }

    /// Takes the whole source as it now stands. `live` while it still grows.
    pub fn set_text(&mut self, text: impl Into<SharedString>, live: bool, cx: &mut Context<Self>) {
        let text = text.into();
        let now = Instant::now();
        let first = self.source.is_empty() && self.layout.is_none() && !live;
        if first {
            self.reveal = Reveal::new(&text, live, now);
        } else {
            let still = cx.reduce_motion();
            self.reveal.set(&self.source, &text, live, still, now);
            if !text.starts_with(self.source.as_ref()) {
                self.invalidate();
                self.fade = Fade::default();
            }
        }
        self.source = text;
        self.streamed |= live;
        cx.notify();
    }

    pub fn source(&self) -> &SharedString {
        &self.source
    }

    /// True while the source streams or the reveal is behind it.
    pub fn busy(&self) -> bool {
        self.reveal.busy(&self.source)
    }

    /// Takes a layout made off the main thread, so the first paint only paints.
    pub fn set_layout(&mut self, layout: Arc<DocLayout>, cx: &mut Context<Self>) {
        self.laid = self.reveal.shown();
        self.fade = Fade::settled(layout.text_len);
        self.layout = Some(layout);
        cx.notify();
    }

    pub fn layout(&self) -> Option<&Arc<DocLayout>> {
        self.layout.as_ref()
    }

    fn parse(source: &str, markdown: bool, files: bool) -> Vec<Block> {
        if markdown {
            text_md::parse(source, Options { files })
        } else {
            text_md::plain(source, Options { files })
        }
    }

    /// Makes `layout` current for the shown source at `width`. Small first
    /// layouts are made here, so a row never changes height once seen. Growth
    /// is laid out on a background thread while the last layout stays up.
    fn ensure(&mut self, params: Params, cx: &mut Context<Self>) {
        let shown = self.source.floor_char_boundary(self.reveal.shown());
        let current = self.layout.as_ref().is_some_and(|l| l.params == params);
        if current && self.laid == shown && !self.recolour {
            self.colour(cx);
            return;
        }
        let system = cx.text_system().clone();
        let source = self.source.clone();
        let (markdown, files) = (self.markdown, self.files);
        let previous = self.layout.clone();
        if !current || shown <= INLINE_LIMIT {
            // A new width lays out afresh, so it keeps its colour by waiting.
            let defer = if self.streamed && (current || previous.is_none()) {
                Defer::New
            } else {
                Defer::Unready
            };
            let blocks = Self::parse(&source[..shown], markdown, files);
            self.layout = Some(Arc::new(DocLayout::build(
                &system,
                blocks,
                params,
                previous.as_deref(),
                defer,
            )));
            self.laid = shown;
            self.recolour = false;
            self.generation += 1;
            self.pending = None;
            self.colour(cx);
            return;
        }
        if self.pending.is_some() {
            return;
        }
        self.recolour = false;
        let generation = self.generation;
        let work = cx.background_spawn(async move {
            let blocks = Self::parse(&source[..shown], markdown, files);
            DocLayout::new(&system, blocks, params, previous.as_deref())
        });
        self.pending = Some(cx.spawn(async move |this, cx| {
            let layout = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.layout = Some(Arc::new(layout));
                    this.laid = shown;
                }
                this.pending = None;
                cx.notify();
            });
        }));
    }

    /// Highlights the code shown plain, off the main thread, and has it laid
    /// out again in colour.
    fn colour(&mut self, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.as_ref().filter(|_| self.colouring.is_none()) else {
            return;
        };
        let waiting: Vec<_> = layout
            .blocks
            .iter()
            .flat_map(|b| b.layout.plain.iter())
            .cloned()
            .collect();
        if waiting.is_empty() {
            return;
        }
        let work = cx.background_spawn(async move {
            for (slot, code) in waiting {
                // Highlighted on a copy, so a layout never waits on the lock.
                let Ok(mut highlighter) = slot.lock().map(|h| h.clone()) else {
                    continue;
                };
                highlighter.prepare(&code);
                if let Ok(mut slot) = slot.lock() {
                    *slot = highlighter;
                }
            }
        });
        self.colouring = Some(cx.spawn(async move |this, cx| {
            work.await;
            let _ = this.update(cx, |this, cx| {
                this.colouring = None;
                this.recolour = true;
                cx.notify();
            });
        }));
    }

    /// Puts one code block on the clipboard and shows that it did.
    fn copy_code(&mut self, block: usize, code: usize, cx: &mut Context<Self>) {
        // The whole source, which the reveal may not have drawn yet.
        let blocks = ProseState::parse(&self.source, self.markdown, self.files);
        let nth: usize = self.layout.as_ref().map_or(code, |l| {
            let before = &l.blocks[..block.min(l.blocks.len())];
            before.iter().map(|b| b.layout.codes.len()).sum::<usize>() + code
        });
        let Some(text) = select::code_blocks(&blocks).get(nth).map(|t| t.to_string()) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some((block, code, Instant::now()));
        let timer = cx.background_executor().timer(COPIED);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    /// Moves the reveal on and asks for the next frame it needs.
    fn animate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.fading |= self.reveal.streaming();
        self.reveal.tick(&self.source, now);
        match self.reveal.next(&self.source, now) {
            Some(wait) if wait.is_zero() => window.request_animation_frame(),
            Some(wait) => {
                let timer = cx.background_executor().timer(wait);
                self.waking = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }));
            }
            None => {}
        }
    }

    /// Starts the fade of what the layout about to be painted has added.
    fn fade_in(&mut self, window: &mut Window, cx: &App) {
        let Some(len) = self.layout.as_ref().map(|l| l.text_len) else {
            return;
        };
        if !self.fading || cx.reduce_motion() {
            self.fade = Fade::settled(len);
            return;
        }
        self.fade.record(len, Instant::now());
        if self.fade.active() {
            window.request_animation_frame();
        } else if !self.reveal.streaming() && self.laid == self.source.len() {
            self.fading = false;
        }
    }
}

fn own_id(entity: gpui::EntityId) -> TextId {
    TextId(1 << 63 | entity.as_u64())
}

type OnAction = Rc<dyn Fn(&Action, &mut Window, &mut App)>;

/// Shows a [`ProseState`] at the width its parent gives it.
pub struct Prose {
    state: Entity<ProseState>,
    on_action: Option<OnAction>,
}

impl Prose {
    pub fn new(state: &Entity<ProseState>) -> Prose {
        Prose {
            state: state.clone(),
            on_action: None,
        }
    }

    /// Called for a click on a link or a file. Without it, web and mail links
    /// open in the system's handler and file names do nothing.
    pub fn on_action(mut self, f: impl Fn(&Action, &mut Window, &mut App) + 'static) -> Prose {
        self.on_action = Some(Rc::new(f));
        self
    }
}

pub struct Prepaint {
    hitbox: gpui::Hitbox,
    layout: Option<Arc<DocLayout>>,
    stops: Vec<AnyElement>,
}

impl Element for Prose {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::NamedInteger(
            "prose".into(),
            self.state.entity_id().as_u64(),
        ))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.state.update(cx, |state, cx| state.animate(window, cx));
        let state = self.state.clone();
        let zoom = cx.theme().zoom();
        let mono = cx.theme().mono();
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.map(f32::from).unwrap_or(match available.width {
                gpui::AvailableSpace::Definite(w) => w.into(),
                _ => 772.0 * zoom,
            });
            let height = state.update(cx, |state, cx| {
                let params = Params {
                    width,
                    zoom,
                    mono: mono.clone(),
                    variant: state.variant,
                };
                state.ensure(params, cx);
                state.layout.as_ref().map_or(0.0, |l| l.height)
            });
            if let Some(baseline) = state
                .read(cx)
                .layout
                .as_ref()
                .and_then(|l| l.first_baseline())
            {
                window.report_baseline(px(baseline));
            }
            size(px(width), px(height))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.state.update(cx, |state, cx| state.fade_in(window, cx));
        let layout = self.state.read(cx).layout.clone();
        let stops = layout
            .as_ref()
            .map_or_else(Vec::new, |l| self.tab_stops(l, bounds.origin, window, cx));
        Prepaint {
            hitbox,
            layout,
            stops,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(layout) = prepaint.layout.clone() else {
            return;
        };
        let row = self.state.read(cx).id(&self.state);
        let window_id = window.window_handle().window_id();
        let scroll = self.state.read(cx).scroll.clone();
        selection::painted(cx, window_id, || Hit {
            row,
            bounds: bounds.intersect(&window.content_mask().bounds),
            origin: bounds.origin,
            kind: HitKind::Prose {
                layout: Arc::downgrade(&layout),
                scroll,
            },
        });
        let selected = selection::range_in(cx, window_id, row, &Doc::Laid(layout.clone()));
        let state = self.state.read(cx);
        let painter = Painter {
            tokens: **cx.theme(),
            zoom: cx.theme().zoom(),
            selection: selection_color(cx.theme().is_dark()),
            selected,
            scroll: state.scroll.clone(),
            fade: state.fade.clone(),
            now: Instant::now(),
            copied: state
                .copied
                .filter(|c| c.2.elapsed() < COPIED)
                .map(|c| (c.0, c.1)),
            busy: state.reveal.busy(&state.source),
            start: 0,
            block: 0,
            quads: Vec::new(),
        };
        let mut regions = Regions::default();
        let origin = bounds.origin;
        let mask = window.content_mask().bounds;
        let first = layout
            .blocks
            .partition_point(|b| origin.y + px(b.y + b.layout.height) < mask.top());
        let mut painter = painter;
        for (i, placed) in layout.blocks.iter().enumerate().skip(first) {
            let at = point(origin.x, origin.y + px(placed.y));
            if at.y > mask.bottom() {
                break;
            }
            painter.start = placed.start;
            painter.block = i;
            painter.items(&placed.layout.items, at, &mut regions, window, cx);
        }
        for quad in std::mem::take(&mut painter.quads) {
            selection::painted_selection(cx, window_id, quad);
        }
        if painter.busy
            && let Some(caret) = layout
                .blocks
                .last()
                .and_then(|b| Some((b.y, caret_after(b)?)))
        {
            let (y, rect) = caret;
            let at = point(origin.x + px(rect.x), origin.y + px(y + rect.y));
            window.paint_quad(fill(
                Bounds::new(at, size(px(rect.w), px(rect.h))),
                painter.tokens.mode,
            ));
        }
        self.listen(regions, &prepaint.hitbox, window);
        for stop in &mut prepaint.stops {
            stop.paint(window, cx);
        }
    }
}

/// Runs what a link or a file name does.
fn follow(action: &Action, on_action: Option<&OnAction>, window: &mut Window, cx: &mut App) {
    match on_action {
        Some(f) => f(action, window, cx),
        None => {
            if let Action::Link(url) = action
                && select::external(url)
            {
                cx.open_url(url);
            }
        }
    }
}

/// What a tab stop does when pressed.
#[derive(Clone)]
enum Press {
    Follow(Action),
    Copy(usize),
}

/// A link or copy button of a block, one box per line it takes.
struct Stop {
    /// Its place among the block's stops.
    nth: usize,
    press: Press,
    boxes: Vec<Bounds<Pixels>>,
}

/// The stops of a block in document order, numbered whether or not they show.
fn stops_in(
    items: &[Item],
    block: usize,
    origin: Point<Pixels>,
    scroll: &HashMap<(usize, usize), f32>,
    clip: Bounds<Pixels>,
    out: &mut Vec<Stop>,
) {
    for item in items {
        match item {
            Item::Hit { rect, action } => {
                let bounds = at(*rect, origin);
                let shown = bounds.intersects(&clip).then_some(bounds);
                match out.last_mut() {
                    Some(Stop {
                        press: Press::Follow(last),
                        boxes,
                        ..
                    }) if last == action => boxes.extend(shown),
                    _ => out.push(Stop {
                        nth: out.len(),
                        press: Press::Follow(action.clone()),
                        boxes: shown.into_iter().collect(),
                    }),
                }
            }
            Item::Copy { rect, code } => {
                let bounds = at(*rect, origin);
                out.push(Stop {
                    nth: out.len(),
                    press: Press::Copy(*code),
                    boxes: bounds
                        .intersects(&clip)
                        .then_some(bounds)
                        .into_iter()
                        .collect(),
                });
            }
            Item::Scroll {
                id,
                view,
                width,
                items,
            } => {
                let max = (width - view.w).max(0.0);
                let offset = scroll
                    .get(&(block, *id))
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, max);
                let inner = point(origin.x - px(offset), origin.y);
                let clip = clip.intersect(&at(*view, origin));
                stops_in(items, block, inner, scroll, clip, out);
            }
            _ => {}
        }
    }
}

impl Prose {
    /// An empty box over each shown link and copy button, for the Tab key to
    /// reach and Enter to press. The pointer is answered by the text itself.
    fn tab_stops(
        &self,
        layout: &DocLayout,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mask = window.content_mask().bounds;
        let scroll = self.state.read(cx).scroll.clone();
        let entity = self.state.entity_id().as_u64();
        let (accent, mode, edge) = {
            let t = cx.theme();
            (t.accent, t.mode, t.edge_focus)
        };
        let zoom = cx.theme().zoom();
        let link_ring = match self.state.read(cx).variant {
            Variant::Message => mode,
            _ => accent,
        };
        let mut out = Vec::new();
        let first = layout
            .blocks
            .partition_point(|b| origin.y + px(b.y + b.layout.height) < mask.top());
        for (block, placed) in layout.blocks.iter().enumerate().skip(first) {
            let top = point(origin.x, origin.y + px(placed.y));
            if top.y > mask.bottom() {
                break;
            }
            let mut stops = Vec::new();
            stops_in(&placed.layout.items, block, top, &scroll, mask, &mut stops);
            for stop in stops {
                if stop.boxes.is_empty() {
                    continue;
                }
                let handle = self.state.update(cx, |state, cx| {
                    state
                        .stops
                        .entry((block, stop.nth))
                        .or_insert_with(|| cx.focus_handle().tab_stop(true))
                        .clone()
                });
                let ringed = handle.is_focused(window) && window.last_input_was_keyboard();
                // Offset from the box and corner radius, as the outlines in CSS.
                let (color, offset, radius) = match stop.press {
                    Press::Follow(_) => (link_ring, 2.0, 3.0),
                    Press::Copy(_) => (edge, 1.0, 8.0),
                };
                for (line, bounds) in stop.boxes.into_iter().enumerate() {
                    let out_by = px((offset + 2.0) * zoom);
                    let ring = ringed.then(|| {
                        div()
                            .absolute()
                            .top(-out_by)
                            .left(-out_by)
                            .right(-out_by)
                            .bottom(-out_by)
                            .rounded(px((radius + offset) * zoom))
                            .border(px(2.0 * zoom))
                            .border_color(color)
                    });
                    let boxed = div()
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .children(ring);
                    let mut element = if line == 0 {
                        let state = self.state.clone();
                        let on_action = self.on_action.clone();
                        let press = stop.press.clone();
                        let name = format!("prose-stop-{entity}-{block}");
                        boxed
                            .id(ElementId::NamedInteger(name.into(), stop.nth as u64))
                            .track_focus(&handle)
                            .on_click(move |event, window, cx| {
                                let ClickEvent::Keyboard(key) = event else {
                                    return;
                                };
                                match &press {
                                    Press::Follow(action) => {
                                        if key.button == KeyboardButton::Enter {
                                            follow(action, on_action.as_ref(), window, cx);
                                        }
                                    }
                                    Press::Copy(code) => {
                                        state.update(cx, |s, cx| s.copy_code(block, *code, cx));
                                    }
                                }
                            })
                            .into_any_element()
                    } else {
                        boxed.into_any_element()
                    };
                    let space = size(
                        AvailableSpace::Definite(bounds.size.width),
                        AvailableSpace::Definite(bounds.size.height),
                    );
                    element.prepaint_as_root(bounds.origin, space, window, cx);
                    out.push(element);
                }
            }
        }
        out
    }
}

/// Where the streaming mark goes, which is only after a block of writing.
fn caret_after(placed: &crate::doc::Placed) -> Option<Rect> {
    if !matches!(
        placed.source,
        Block::Paragraph(_) | Block::Heading(..) | Block::List(_)
    ) {
        return None;
    }
    let last = placed.layout.items.iter().rev().find_map(|i| match i {
        Item::Run(run) => Some(run),
        _ => None,
    })?;
    let size = f32::from(last.line.font_size);
    let bottom = last.baseline + 0.13 * size;
    Some(Rect::new(
        last.x + last.width + 3.0,
        bottom - 0.95 * size,
        2.0,
        0.95 * size,
    ))
}

/// Places on screen that answer the pointer, found while painting.
#[derive(Default)]
struct Regions {
    hits: Vec<(Bounds<Pixels>, Action)>,
    copies: Vec<(Bounds<Pixels>, usize, usize)>,
    scrolls: Vec<(Bounds<Pixels>, (usize, usize), f32)>,
}

struct Painter {
    tokens: Tokens,
    zoom: f32,
    selection: Hsla,
    selected: Range<usize>,
    scroll: HashMap<(usize, usize), f32>,
    fade: Fade,
    now: Instant,
    copied: Option<(usize, usize)>,
    busy: bool,
    start: usize,
    block: usize,
    /// The selection's quads, in the window.
    quads: Vec<Bounds<Pixels>>,
}

fn at(rect: Rect, origin: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(origin.x + px(rect.x), origin.y + px(rect.y)),
        size(px(rect.w), px(rect.h)),
    )
}

pub(crate) fn icon_bytes(icon: Icon) -> (&'static str, &'static [u8]) {
    match icon {
        Icon::File => ("text/File.svg", include_bytes!("../assets/File.svg")),
        Icon::FileCode => (
            "text/FileCode.svg",
            include_bytes!("../assets/FileCode.svg"),
        ),
        Icon::FileImage => (
            "text/FileImage.svg",
            include_bytes!("../assets/FileImage.svg"),
        ),
        Icon::FileText => (
            "text/FileText.svg",
            include_bytes!("../assets/FileText.svg"),
        ),
        Icon::Check => ("text/Check.svg", include_bytes!("../assets/Check.svg")),
    }
}

/// The blur a word starts with, as a standard deviation in CSS px.
const BLUR: f32 = 3.0;
const COPIES: usize = 12;

/// Where to draw a glyph and its copies so that it looks blurred at `alpha`,
/// and the opacity of each. The copies close in and give way to the glyph as
/// it becomes solid, and all of them together weigh no more than `alpha`.
fn soft(alpha: f32, zoom: f32) -> impl Iterator<Item = (Point<Pixels>, f32)> {
    let halo = 1.0 - alpha;
    let deviation = BLUR * zoom * halo;
    let around = (0..COPIES).map(move |i| {
        let ring = (i as f32 + 0.5) / COPIES as f32;
        let reach = deviation * (-2.0 * (1.0 - ring).ln()).sqrt();
        // The golden angle spreads them evenly.
        let turn = i as f32 * 2.399_963;
        let offset = point(px(reach * turn.cos()), px(reach * turn.sin()));
        (offset, alpha * halo / COPIES as f32)
    });
    around
        .chain([(Point::default(), alpha * alpha)])
        .filter(move |_| alpha > 0.0)
}

impl Painter {
    fn items(
        &mut self,
        items: &[Item],
        origin: Point<Pixels>,
        regions: &mut Regions,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = window.content_mask().bounds;
        for item in items {
            match item {
                Item::Quad {
                    rect,
                    fill: background,
                    radius,
                    border,
                } => {
                    let bounds = at(*rect, origin);
                    if !bounds.intersects(&mask) {
                        continue;
                    }
                    let none = gpui::transparent_black();
                    window.paint_quad(quad(
                        bounds,
                        px(*radius),
                        background.map_or(none, |i| i.color(&self.tokens)),
                        px(if border.is_some() { 1.0 } else { 0.0 }),
                        border.map_or(none, |i| i.color(&self.tokens)),
                        gpui::BorderStyle::Solid,
                    ));
                }
                Item::Run(run) => {
                    let top = origin.y + px(run.top);
                    if top > mask.bottom() || top + px(run.height) < mask.top() {
                        continue;
                    }
                    self.run(run, origin, window);
                }
                Item::Math {
                    x,
                    baseline,
                    em,
                    math,
                    ink,
                    top,
                    height,
                    range,
                } => {
                    let left = origin.x + px(*x);
                    if self.overlaps(range) {
                        let b = Bounds::new(
                            point(left, origin.y + px(*top)),
                            size(px(math.width * em), px(*height)),
                        );
                        self.selected_quad(b, window);
                    }
                    let alpha = self.fade.alpha(self.start + range.start, self.now);
                    let color = ink.color(&self.tokens).opacity(alpha);
                    crate::paint_math::paint(
                        math,
                        point(left, origin.y + px(*baseline)),
                        *em,
                        color,
                        window,
                    );
                }
                Item::Icon { rect, icon, ink } => {
                    let (path, data) = icon_bytes(*icon);
                    let _ = window.paint_svg(
                        at(*rect, origin),
                        path.into(),
                        Some(data),
                        TransformationMatrix::unit(),
                        ink.color(&self.tokens),
                        cx,
                    );
                }
                Item::Caret(_) => {}
                Item::Scroll {
                    id,
                    view,
                    width,
                    items,
                } => {
                    let key = (self.block, *id);
                    let max = (width - view.w).max(0.0);
                    let offset = self
                        .scroll
                        .get(&key)
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, max);
                    let bounds = at(*view, origin);
                    if !bounds.intersects(&mask) {
                        continue;
                    }
                    regions.scrolls.push((bounds, key, max));
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        self.items(
                            items,
                            point(origin.x - px(offset), origin.y),
                            regions,
                            window,
                            cx,
                        );
                    });
                }
                Item::Copy { rect, code } => {
                    let bounds = at(*rect, origin);
                    let done = self.copied == Some((self.block, *code));
                    let (path, data): (&str, &[u8]) = if done {
                        ("text/Check.svg", include_bytes!("../assets/Check.svg"))
                    } else {
                        ("text/Copy.svg", include_bytes!("../assets/Copy.svg"))
                    };
                    let hovered = bounds.contains(&window.mouse_position());
                    let back = if hovered { Ink::Border } else { Ink::Surface2 };
                    window.paint_quad(fill(bounds, back.color(&self.tokens)).corner_radii(px(8.0)));
                    let inset = bounds.size.width * (6.0 / 26.0);
                    let inner = Bounds::new(
                        bounds.origin + point(inset, inset),
                        size(
                            bounds.size.width - inset * 2.0,
                            bounds.size.height - inset * 2.0,
                        ),
                    );
                    let _ = window.paint_svg(
                        inner,
                        path.to_string().into(),
                        Some(data),
                        TransformationMatrix::unit(),
                        self.tokens.muted,
                        cx,
                    );
                    regions.copies.push((bounds, self.block, *code));
                }
                Item::Hit { rect, action } => {
                    regions.hits.push((
                        at(*rect, origin).intersect(&window.content_mask().bounds),
                        action.clone(),
                    ));
                }
            }
        }
    }

    fn selected_quad(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        window.paint_quad(fill(bounds, self.selection));
        self.quads.push(bounds);
    }

    fn overlaps(&self, range: &Range<usize>) -> bool {
        self.start + range.start < self.selected.end && self.start + range.end > self.selected.start
    }

    fn run(&mut self, run: &Run, origin: Point<Pixels>, window: &mut Window) {
        let left = origin.x + px(run.x);
        let baseline = origin.y + px(run.baseline);
        if self.overlaps(&run.range) {
            // A run whose text is not the block's own is selected whole.
            let exact = run.range.len() == run.text.len();
            let a = (self
                .selected
                .start
                .saturating_sub(self.start + run.range.start))
            .min(run.text.len());
            let b = (self.selected.end - self.start - run.range.start).min(run.text.len());
            let (x0, x1) = if exact {
                (
                    run.line.x_for_index(run.text.floor_char_boundary(a)),
                    run.line.x_for_index(run.text.floor_char_boundary(b)),
                )
            } else {
                (px(0.0), px(run.width))
            };
            let bounds = Bounds::new(
                point(left + x0, origin.y + px(run.top)),
                size(x1 - x0, px(run.height)),
            );
            self.selected_quad(bounds, window);
        }
        let color = run.ink.color(&self.tokens);
        let font_size = run.line.font_size;
        let fading = self.fade.active();
        let (mut word, mut alpha) = (usize::MAX, 1.0);
        for shaped in &run.line.runs {
            for glyph in &shaped.glyphs {
                if fading {
                    let head = &run.text[..run.text.floor_char_boundary(glyph.index)];
                    let begins = head.rfind(' ').map_or(0, |i| i + 1);
                    if begins != word {
                        word = begins;
                        alpha = self
                            .fade
                            .alpha(self.start + run.range.start + begins, self.now);
                    }
                }
                let origin = point(left + glyph.position.x, baseline + glyph.position.y);
                if glyph.is_emoji {
                    // An emoji has no opacity, so it appears half way.
                    if alpha >= 0.5 {
                        let _ = window.paint_emoji(origin, shaped.font_id, glyph.id, font_size);
                    }
                } else if alpha < 1.0 {
                    for (offset, share) in soft(alpha, self.zoom) {
                        let _ = window.paint_glyph(
                            origin + offset,
                            shaped.font_id,
                            glyph.id,
                            font_size,
                            color.opacity(share),
                        );
                    }
                } else {
                    let _ = window.paint_glyph(origin, shaped.font_id, glyph.id, font_size, color);
                }
            }
        }
        if gpui::RECORDS_PAINTED_TEXT
            && let Some(tabs) = run.recorded
        {
            let at = point(left - px(tabs), baseline);
            let width = px(run.width + tabs);
            window.record_painted_text_styled(&run.text, at, width, font_size, color);
        }
        if run.underline || run.strike {
            let color = color.opacity(if fading { alpha } else { 1.0 });
            let thickness = (font_size / 15.0).max(px(1.0));
            let y = if run.underline {
                baseline + px(2.0)
            } else {
                baseline - font_size * 0.3
            };
            let bounds = Bounds::new(point(left, y), size(px(run.width), thickness));
            window.paint_quad(fill(bounds, color));
        }
    }
}

impl Prose {
    fn listen(&self, regions: Regions, hitbox: &gpui::Hitbox, window: &mut Window) {
        let mouse = window.mouse_position();
        if regions.hits.iter().any(|h| h.0.contains(&mouse))
            || regions.copies.iter().any(|c| c.0.contains(&mouse))
        {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        } else {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }

        let hover = hitbox.clone();
        let regions = Rc::new(regions);
        let found = regions.clone();
        // A press on the copy button does not start a selection.
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && hover.is_hovered(window)
                && found.copies.iter().any(|c| c.0.contains(&event.position))
            {
                cx.stop_propagation();
            }
        });

        let state = self.state.clone();
        let hover = hitbox.clone();
        let found = regions.clone();
        let on_action = self.on_action.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hover.is_hovered(window)
            {
                return;
            }
            if let Some(&(_, block, code)) =
                found.copies.iter().find(|c| c.0.contains(&event.position))
            {
                state.update(cx, |state, cx| state.copy_code(block, code, cx));
                return;
            }
            // A drag that selected text is not a click.
            if selection::has_range(cx, window.window_handle().window_id()) {
                return;
            }
            if let Some((_, action)) = found.hits.iter().find(|h| h.0.contains(&event.position)) {
                follow(action, on_action.as_ref(), window, cx);
            }
        });

        let state = self.state.clone();
        let hover = hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hover.should_handle_scroll(window) {
                return;
            }
            let delta = event.delta.pixel_delta(px(20.0));
            let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
            if dx.abs() <= dy.abs() {
                return;
            }
            let Some(&(_, key, max)) = regions
                .scrolls
                .iter()
                .find(|s| s.0.contains(&event.position))
            else {
                return;
            };
            state.update(cx, |state, cx| {
                let now = state
                    .scroll
                    .get(&key)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, max);
                let next = (now - dx).clamp(0.0, max);
                if next != now {
                    state.scroll.insert(key, next);
                    cx.stop_propagation();
                    cx.notify();
                }
            });
        });
        // Hover changes on the buttons need a repaint.
        let id = self.state.entity_id();
        let over = Rc::new(Cell::new(false));
        window.on_mouse_event(move |_: &gpui::MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && !over.replace(true) {
                cx.notify(id);
            }
        });
    }
}
