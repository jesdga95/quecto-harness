//! A virtualised column of rows of changing height. Only the rows in view are
//! built. The position is a row and an offset into it, so a height changing
//! above the view does not move what is read.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Element, ElementId,
    EntityId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Size,
    Style, Window, point, px, size,
};
use gpui_base::ScrollbarHandle;

/// Where the view starts: a row and how far into it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub row: usize,
    pub offset: f32,
}

#[derive(Default)]
struct Inner {
    keys: Vec<SharedString>,
    heights: Vec<f32>,
    /// Heights as last measured, kept across changes of the rows.
    known: HashMap<SharedString, f32>,
    total: f32,
    /// None holds the view at the end.
    anchor: Option<Position>,
    /// The first row on screen at the last layout.
    top: Position,
    /// Goes back to the end when the content changes, as a reader near it expects.
    follow: bool,
    /// Distance from the end within which the reader still follows.
    slack: f32,
    viewport: Bounds<Pixels>,
    /// The content height at the last layout, to tell that the content changed.
    laid_total: f32,
    dragging: Option<f32>,
    /// A selection is being dragged from inside the list.
    selecting: Option<Point<Pixels>>,
    view: Option<EntityId>,
}

/// The rows and the scroll position, held by the view that draws the list. It
/// is also the handle of the list's scrollbar.
#[derive(Clone, Default)]
pub struct VList(Rc<RefCell<Inner>>);

impl Inner {
    fn viewport_height(&self) -> f32 {
        f32::from(self.viewport.size.height)
    }

    fn above(&self, row: usize) -> f32 {
        self.heights[..row.min(self.heights.len())].iter().sum()
    }

    /// The distance scrolled from the start of the content.
    fn scrolled(&self) -> f32 {
        let end = (self.total - self.viewport_height()).max(0.0);
        match self.anchor {
            None => end,
            Some(at) => (self.above(at.row) + at.offset).clamp(0.0, end),
        }
    }

    fn record(&mut self, row: usize, height: f32) {
        let was = self.heights[row];
        if was != height {
            self.heights[row] = height;
            self.total += height - was;
        }
        self.known.insert(self.keys[row].clone(), height);
    }

    fn scroll_to(&mut self, y: f32) {
        let end = (self.total - self.viewport_height()).max(0.0);
        let y = y.clamp(0.0, end);
        if y >= end - 0.5 {
            self.anchor = None;
        } else {
            let (mut row, mut left) = (0, y);
            while row + 1 < self.heights.len() && left >= self.heights[row] {
                left -= self.heights[row];
                row += 1;
            }
            self.anchor = Some(Position { row, offset: left });
            self.top = Position { row, offset: left };
        }
        self.follow = end - y < self.slack;
    }

    fn wheel(&mut self, dy: f32) -> bool {
        let end = self.total - self.viewport_height();
        if end <= 0.0 || (self.anchor.is_none() && dy <= 0.0) {
            return false;
        }
        // The offset may leave its row: layout walks to the right one, measuring
        // every row it passes, so the distance moved is exact.
        let mut at = match self.anchor {
            Some(at) => at,
            None => self.top,
        };
        at.offset -= dy;
        self.anchor = Some(at);
        let from_end = self.total - self.viewport_height() - (self.above(at.row) + at.offset);
        self.follow = from_end < self.slack;
        true
    }
}

impl VList {
    /// `slack` is how near the end, in window pixels, still counts as at it.
    pub fn new(slack: f32) -> VList {
        let list = VList::default();
        {
            let mut inner = list.0.borrow_mut();
            inner.follow = true;
            inner.slack = slack;
        }
        list
    }

    /// Takes the rows as they now are, each with a height to assume until it has
    /// been drawn. The position stays on the row it was on.
    pub fn set_rows(&self, rows: impl IntoIterator<Item = (SharedString, f32)>) {
        let mut inner = self.0.borrow_mut();
        let mut keys = Vec::new();
        let mut heights = Vec::new();
        let mut total = 0.0;
        for (key, estimate) in rows {
            let height = inner.known.get(&key).copied().unwrap_or(estimate);
            total += height;
            keys.push(key);
            heights.push(height);
        }
        let moved = |at: Position, inner: &Inner| {
            if inner.keys.get(at.row) == keys.get(at.row) && at.row < keys.len() {
                return Some(at);
            }
            // The row itself, or else the nearest one before it that remains.
            let index: HashMap<&SharedString, usize> =
                keys.iter().enumerate().map(|(i, k)| (k, i)).collect();
            (0..=at.row.min(inner.keys.len().saturating_sub(1)))
                .rev()
                .find_map(|row| {
                    let found = *index.get(inner.keys.get(row)?)?;
                    let offset = if row == at.row { at.offset } else { 0.0 };
                    Some(Position { row: found, offset })
                })
        };
        let anchor = inner.anchor.and_then(|at| moved(at, &inner));
        let top = moved(inner.top, &inner).unwrap_or_default();
        inner.anchor = anchor;
        inner.top = top;
        inner.keys = keys;
        inner.heights = heights;
        inner.total = total;
    }

    /// Sets a height worked out ahead of drawing, for a row not yet seen.
    pub fn suggest(&self, key: &SharedString, height: f32) {
        let mut inner = self.0.borrow_mut();
        if let Some(row) = inner.keys.iter().position(|k| k == key) {
            inner.record(row, height);
        } else {
            inner.known.insert(key.clone(), height);
        }
    }

    /// Forgets every row and holds the end, for another conversation.
    pub fn reset(&self) {
        let mut inner = self.0.borrow_mut();
        let (slack, viewport) = (inner.slack, inner.viewport);
        *inner = Inner {
            follow: true,
            slack,
            viewport,
            ..Inner::default()
        };
    }

    pub fn to_end(&self) {
        let mut inner = self.0.borrow_mut();
        inner.anchor = None;
        inner.follow = true;
    }

    /// Whether the reader is at the end, or near enough to be followed.
    pub fn following(&self) -> bool {
        self.0.borrow().follow
    }

    pub fn scrolled(&self) -> f32 {
        self.0.borrow().scrolled()
    }

    /// Scrolls to a distance from the start of the content.
    pub fn scroll_to(&self, y: f32) {
        self.0.borrow_mut().scroll_to(y);
    }

    pub fn viewport(&self) -> Bounds<Pixels> {
        self.0.borrow().viewport
    }

    pub fn total(&self) -> f32 {
        self.0.borrow().total
    }
}

impl ScrollbarHandle for VList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().viewport
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.0), px(-self.0.borrow().scrolled()))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let mut inner = self.0.borrow_mut();
        inner.scroll_to(-f32::from(offset.y));
    }

    fn content_size(&self) -> Size<Pixels> {
        let inner = self.0.borrow();
        let total = inner.dragging.unwrap_or(inner.total);
        size(
            inner.viewport.size.width,
            px(total.max(inner.viewport_height())),
        )
    }

    fn start_drag(&self) {
        let mut inner = self.0.borrow_mut();
        inner.dragging = Some(inner.total);
    }

    fn end_drag(&self) {
        self.0.borrow_mut().dragging = None;
    }
}

type Render = Box<dyn FnMut(usize, &mut Window, &mut App) -> AnyElement>;

pub struct List {
    id: ElementId,
    state: VList,
    /// The list takes the height of its rows, up to this many window pixels.
    fit: Option<f32>,
    /// A row built even while out of view, since it holds the keyboard.
    keep: Option<usize>,
    render: Render,
}

pub fn list(
    id: impl Into<ElementId>,
    state: &VList,
    render: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> List {
    List {
        id: id.into(),
        state: state.clone(),
        fit: None,
        keep: None,
        render: Box::new(render),
    }
}

impl List {
    pub fn fit(mut self, max: f32) -> List {
        self.fit = Some(max);
        self
    }

    pub fn keep(mut self, row: Option<usize>) -> List {
        self.keep = row;
        self
    }

    fn row(
        &mut self,
        row: usize,
        width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> (AnyElement, f32) {
        let mut element = (self.render)(row, window, cx);
        let space = size(AvailableSpace::Definite(width), AvailableSpace::MinContent);
        let height = f32::from(element.layout_as_root(space, window, cx).height);
        self.state.0.borrow_mut().record(row, height);
        (element, height)
    }

    /// Lays out the rows that fill `height`, and returns them with their tops
    /// relative to the view.
    fn fill(
        &mut self,
        width: Pixels,
        height: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(usize, f32, AnyElement)> {
        let count = self.state.0.borrow().keys.len();
        let mut out: Vec<(usize, f32, AnyElement)> = Vec::new();
        if count == 0 {
            return out;
        }
        let anchor = self.state.0.borrow().anchor;
        if let Some(mut at) = anchor {
            at.row = at.row.min(count - 1);
            let mut laid: HashMap<usize, (AnyElement, f32)> = HashMap::new();
            while at.offset < 0.0 && at.row > 0 {
                at.row -= 1;
                let row = self.row(at.row, width, window, cx);
                at.offset += row.1;
                laid.insert(at.row, row);
            }
            at.offset = at.offset.max(0.0);
            loop {
                laid.entry(at.row)
                    .or_insert_with(|| self.row(at.row, width, window, cx));
                let h = laid[&at.row].1;
                if at.offset < h || at.row + 1 >= count {
                    break;
                }
                at.offset -= h;
                laid.remove(&at.row);
                at.row += 1;
            }
            let mut y = -at.offset;
            let mut row = at.row;
            while row < count && y < height {
                let (element, h) = match laid.remove(&row) {
                    Some(done) => done,
                    None => self.row(row, width, window, cx),
                };
                out.push((row, y, element));
                y += h;
                row += 1;
            }
            // Short of the end, or exactly at it: the end holds the view.
            if row < count || y > height + 0.5 {
                let mut inner = self.state.0.borrow_mut();
                inner.anchor = Some(at);
                inner.top = at;
                return out;
            }
            self.state.0.borrow_mut().anchor = None;
        }
        // From the end backwards, using what is already laid out.
        let mut laid: HashMap<usize, (AnyElement, f32)> = out
            .into_iter()
            .map(|(row, _, element)| {
                let h = self.state.0.borrow().heights[row];
                (row, (element, h))
            })
            .collect();
        let mut rows = Vec::new();
        let mut filled = 0.0;
        let mut row = count;
        while row > 0 && filled < height {
            row -= 1;
            let (element, h) = match laid.remove(&row) {
                Some(done) => done,
                None => self.row(row, width, window, cx),
            };
            filled += h;
            rows.push((row, element, h));
        }
        // Content shorter than the view starts at its top.
        let mut y = (height - filled).min(0.0);
        let top = Position {
            row,
            offset: (filled - height).max(0.0),
        };
        self.state.0.borrow_mut().top = top;
        rows.into_iter()
            .rev()
            .map(|(row, element, h)| {
                let at = y;
                y += h;
                (row, at, element)
            })
            .collect()
    }
}

pub struct Prepaint {
    hitbox: Hitbox,
    rows: Vec<AnyElement>,
}

impl Element for List {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        match self.fit {
            Some(max) => {
                let total = self.state.0.borrow().total;
                style.size.height = px(total.min(max)).into();
                style.flex_shrink = 0.0;
            }
            None => style.size.height = gpui::relative(1.0).into(),
        }
        (window.request_layout(style, None, cx), ())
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
        let height = match self.fit {
            Some(max) => max,
            None => f32::from(bounds.size.height),
        };
        {
            let mut inner = self.state.0.borrow_mut();
            inner.view = Some(window.current_view());
            if inner.viewport.size.width != bounds.size.width {
                // Heights measured at another width are still the best guess.
                inner.known.clear();
            }
            inner.viewport = bounds;
            // New content takes a reader near the end back to it.
            if inner.follow && inner.total != inner.laid_total {
                inner.anchor = None;
            }
        }
        let before = self.state.0.borrow().total;
        let mut rows = self.fill(bounds.size.width, height, window, cx);
        let grew = {
            let inner = self.state.0.borrow();
            inner.follow && inner.anchor.is_some() && inner.total != before
        };
        if grew {
            self.state.0.borrow_mut().anchor = None;
            rows = self.fill(bounds.size.width, height, window, cx);
        }
        {
            let mut inner = self.state.0.borrow_mut();
            inner.laid_total = inner.total;
            if let Some(max) = self.fit
                && (inner.total.min(max) - f32::from(bounds.size.height)).abs() > 0.5
            {
                window.request_animation_frame();
            }
        }
        let kept = self
            .keep
            .filter(|k| *k < self.state.0.borrow().keys.len() && !rows.iter().any(|r| r.0 == *k));
        let kept = kept.map(|row| (row, self.row(row, bounds.size.width, window, cx).0));

        let mut elements = Vec::with_capacity(rows.len() + 1);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (_, y, mut element) in rows {
                element.prepaint_at(bounds.origin + point(px(0.0), px(y)), window, cx);
                elements.push(element);
            }
            if let Some((_, mut element)) = kept {
                element.prepaint_at(bounds.origin + point(px(0.0), px(-100_000.0)), window, cx);
                elements.push(element);
            }
        });
        Prepaint {
            hitbox,
            rows: elements,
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
        let view = window.current_view();
        // Registered before the rows paint, so a box inside a row that scrolls
        // hears the wheel first and can keep it.
        let state = self.state.clone();
        let id = prepaint.hitbox.id;
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !id.should_handle_scroll(window) {
                return;
            }
            let dy = f32::from(event.delta.pixel_delta(px(20.0)).y);
            if dy != 0.0 && state.0.borrow_mut().wheel(dy) {
                cx.notify(view);
                cx.stop_propagation();
            }
        });

        // A selection dragged past the top or bottom scrolls, as a page does.
        let state = self.state.clone();
        let hitbox = prepaint.hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                state.0.borrow_mut().selecting = Some(event.position);
            }
        });
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            let mut inner = state.0.borrow_mut();
            if phase == DispatchPhase::Bubble && inner.selecting.is_some() {
                inner.selecting = Some(event.position);
                let past = event.position.y < inner.viewport.top()
                    || event.position.y > inner.viewport.bottom();
                if past {
                    cx.notify(view);
                }
            }
        });
        let state = self.state.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| {
            state.0.borrow_mut().selecting = None;
        });
        let drag = {
            let inner = self.state.0.borrow();
            inner
                .selecting
                .filter(|_| inner.dragging.is_none())
                .map(|p| {
                    let (top, bottom) = (inner.viewport.top(), inner.viewport.bottom());
                    f32::from((top - p.y).max(px(0.0))) - f32::from((p.y - bottom).max(px(0.0)))
                })
        };
        if let Some(by) = drag.filter(|d| *d != 0.0)
            && window.mouse_position().x >= bounds.left()
            && self.state.0.borrow_mut().wheel(by.clamp(-40.0, 40.0) * 0.5)
        {
            window.request_animation_frame();
        }

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for element in &mut prepaint.rows {
                element.paint(window, cx);
            }
        });
    }
}
