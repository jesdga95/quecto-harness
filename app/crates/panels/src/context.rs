//! The context section: the window as a ring of its parts, every window, how it
//! grew, what the session spent, and compaction held below the scroll.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, Entity, HitboxBehavior, Hsla,
    MouseMoveEvent, PathBuilder, PathStyle, Pixels, Point as Pt, ScrollHandle, SharedString,
    StrokeOptions, TextAlign, TextRun, Window, canvas, div, fill, font, point, px, relative, size,
};
use state::Store;
use state::client::{TranscriptItem as Item, TurnCost, TurnStatus};
use state::format::{Level, duration, k, level};
use theme::{ActiveTheme as _, FontExt as _, fade, u, zoomed};
use ui::{Icon, Scroll, Tooltip, transition};

use theme::motion::mix;

use crate::chrome::{self, text};
use crate::measure::{self, Point, Sums, nice_ceil, round};

/// The ring is drawn in a 160 box shown at this many CSS px.
const GAUGE: f32 = 148.0;
const RING: f32 = 62.0;
/// The growth chart's height, and where its plot starts and ends.
const H: f32 = 150.0;
const TOP: f32 = 10.0;
const BASE: f32 = 124.0;
/// The floor of the bars.
const BARS: f32 = 108.0;
/// How many turns the bars and the request columns hold.
const MOST: usize = 16;
/// How arcs ease to a new fill.
const ARC: std::time::Duration = std::time::Duration::from_millis(220);

#[derive(Clone, Copy)]
enum Seg {
    System,
    Agents,
    Tools,
    Messages,
    Plain,
    Lighter(u8),
}

impl Seg {
    fn colour(self, cx: &App) -> Hsla {
        let t = cx.theme();
        match self {
            Seg::System => t.c_system,
            Seg::Agents => t.c_agents,
            Seg::Tools => t.c_tools,
            Seg::Messages => t.c_msg,
            Seg::Plain => t.ok,
            Seg::Lighter(step) => mix(t.page, t.c_agents, [1.0, 0.66, 0.4, 0.22][step as usize]),
        }
    }
}

fn estimate(n: i64, is: bool) -> String {
    format!("{}{}", if is { "~" } else { "" }, k(n))
}

fn percent(part: f64, whole: f64) -> String {
    let share = if whole > 0.0 { part / whole } else { 0.0 };
    format!("{:.1}%", share * 100.0)
}

fn dot(colour: Hsla) -> Div {
    div().flex_shrink_0().size(u(7.0)).rounded_full().bg(colour)
}

/// A figure or a count, in the code face.
fn num(s: impl Into<SharedString>, cx: &App) -> Div {
    div().mono(cx).whitespace_nowrap().child(s.into())
}

/// A section's heading: its name on the left, a figure on the right.
fn heading(left: impl IntoElement, right: impl IntoElement, cx: &App) -> Div {
    text(11.5)
        .flex()
        .items_baseline()
        .justify_between()
        .gap(u(12.0))
        .mb(u(10.0))
        .text_color(cx.theme().muted)
        .medium()
        .child(left)
        .child(
            div()
                .flex_shrink_0()
                .font_family(theme::SANS)
                .font_weight(gpui::FontWeight::NORMAL)
                .text_size(u(11.5))
                .line_height(gpui::relative(theme::LINE_HEIGHT))
                .whitespace_nowrap()
                .child(right),
        )
}

/// A part that takes `n` shares of what its row has left, at least 3 px.
fn share(n: f32, colour: Hsla) -> Div {
    let mut part = div().min_w(u(3.0)).h_full().bg(colour);
    part.style().flex_grow = Some(n);
    part.style().flex_shrink = Some(1.0);
    part.style().flex_basis = Some(px(0.0).into());
    part
}

fn mini(parts: impl IntoIterator<Item = (f32, Hsla)>) -> Div {
    div()
        .flex()
        .gap(u(2.0))
        .w_full()
        .h(u(6.0))
        .children(parts.into_iter().map(|(n, c)| share(n, c).rounded(u(2.0))))
}

/// A font for text painted onto a chart.
struct Ink {
    mono: bool,
    size: f32,
    colour: Hsla,
}

/// Where `x` falls on the painted text.
#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Start,
    Middle,
}

/// Paints a line with its baseline at `at`, as SVG text is placed.
fn paint_text(
    s: &str,
    ink: &Ink,
    anchor: Anchor,
    at: Pt<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let family: SharedString = if ink.mono {
        cx.theme().mono()
    } else {
        theme::SANS_MEDIUM.into()
    };
    let size = zoomed(ink.size, cx);
    let run = TextRun {
        len: s.len(),
        font: font(family),
        color: ink.colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(s.to_owned().into(), size, &[run], None);
    let height = size * theme::LINE_HEIGHT;
    let x = match anchor {
        Anchor::Start => at.x,
        Anchor::Middle => at.x - line.width / 2.0,
    };
    let y = at.y - gpui::first_baseline(height, line.ascent, line.descent);
    let _ = line.paint(point(x, y), height, TextAlign::Left, None, window, cx);
}

fn stroked(width: Pixels, points: &[Pt<Pixels>], dash: &[Pixels]) -> Option<gpui::Path> {
    let mut path = PathBuilder::stroke(width).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: f32::from(width),
        line_join: gpui::LineJoin::Round,
        ..Default::default()
    }));
    if !dash.is_empty() {
        path = path.dash_array(dash);
    }
    let (first, rest) = points.split_first()?;
    path.move_to(*first);
    for p in rest {
        path.line_to(*p);
    }
    path.build().ok()
}

fn stroke(width: Pixels, points: &[Pt<Pixels>], colour: Hsla, window: &mut Window) {
    if let Some(path) = stroked(width, points, &[]) {
        window.paint_path(path, colour);
    }
}

/// A rule 1 px thick and `long` device-independent px long, in dashes. The dash
/// and gap are in CSS px.
fn dashes(
    from: Pt<Pixels>,
    long: f32,
    (dash, gap): (f32, f32),
    across: bool,
    zoom: f32,
    colour: Hsla,
    window: &mut Window,
) {
    let mut at = 0.0;
    while at < long {
        let run = px((dash * zoom).min(long - at));
        let (offset, run) = if across {
            (point(px(at), px(0.0)), size(run, px(zoom)))
        } else {
            (point(px(0.0), px(at)), size(px(zoom), run))
        };
        window.paint_quad(fill(Bounds::new(from + offset, run), colour));
        at += (dash + gap) * zoom;
    }
}

fn disc(centre: Pt<Pixels>, radius: Pixels, colour: Hsla, window: &mut Window) {
    let bounds = Bounds::new(
        point(centre.x - radius, centre.y - radius),
        size(radius * 2.0, radius * 2.0),
    );
    window.paint_quad(fill(bounds, colour).corner_radii(radius));
}

struct Band {
    seg: Seg,
    label: SharedString,
    share: f32,
}

/// The point on a circle `turn` of the way round from the top.
fn on_circle(centre: Pt<Pixels>, radius: Pixels, turn: f32) -> Pt<Pixels> {
    let angle = turn * std::f32::consts::TAU;
    point(
        centre.x + radius * angle.sin(),
        centre.y - radius * angle.cos(),
    )
}

/// A band of the ring from `from`, `share` of the circle long, with square ends.
fn arc(
    centre: Pt<Pixels>,
    radius: Pixels,
    width: Pixels,
    from: f32,
    share: f32,
    colour: Hsla,
    window: &mut Window,
) {
    if share <= 0.0 {
        return;
    }
    let share = share.min(1.0);
    let (outer, inner) = (radius + width / 2.0, radius - width / 2.0);
    // Halves, since one arc cannot close a circle or tell which way is long.
    let mut path = PathBuilder::fill();
    let (mid, to) = (from + share / 2.0, from + share);
    let radii = |r: Pixels| point(r, r);
    path.move_to(on_circle(centre, outer, from));
    for turn in [mid, to] {
        path.arc_to(
            radii(outer),
            px(0.0),
            false,
            true,
            on_circle(centre, outer, turn),
        );
    }
    path.line_to(on_circle(centre, inner, to));
    for turn in [mid, from] {
        path.arc_to(
            radii(inner),
            px(0.0),
            false,
            false,
            on_circle(centre, inner, turn),
        );
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

struct Gauge {
    arcs: Vec<(Hsla, f32)>,
    tick: Option<f32>,
    big: String,
    big_ink: Hsla,
    small: String,
}

fn gauge(g: Gauge) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let t = cx.theme();
            let (track, warn, text, muted) = (t.border, t.warn, g.big_ink, t.muted);
            let scale = GAUGE / 160.0;
            let one = zoomed(scale, cx);
            let unit = |n: f32| one * n;
            let centre = bounds.center();
            let (radius, width) = (unit(RING), unit(12.0));
            let ring = |colour| {
                let outer = radius + width / 2.0;
                let square = Bounds::new(
                    point(centre.x - outer, centre.y - outer),
                    size(outer * 2.0, outer * 2.0),
                );
                gpui::quad(
                    square,
                    outer,
                    gpui::transparent_black(),
                    width,
                    colour,
                    Default::default(),
                )
            };
            window.paint_quad(ring(track));
            let mut at = 0.0;
            for (colour, share) in &g.arcs {
                if *share >= 1.0 {
                    window.paint_quad(ring(*colour));
                } else {
                    arc(centre, radius, width, at, *share, *colour, window);
                }
                at += share;
            }
            if let Some(turn) = g.tick {
                let (from, to) = (unit(73.0), unit(51.0));
                let ends = [on_circle(centre, from, turn), on_circle(centre, to, turn)];
                stroke(unit(3.0), &ends, warn, window);
                for end in ends {
                    disc(end, unit(1.5), warn, window);
                }
            }
            let big = Ink {
                mono: false,
                size: 28.0 * scale,
                colour: text,
            };
            let at = point(centre.x, centre.y + unit(6.0));
            paint_text(&g.big, &big, Anchor::Middle, at, window, cx);
            let small = Ink {
                mono: true,
                size: 11.0 * scale,
                colour: muted,
            };
            let at = point(centre.x, centre.y + unit(26.0));
            paint_text(&g.small, &small, Anchor::Middle, at, window, cx);
        },
    )
    .size(u(GAUGE))
    .flex_shrink_0()
}

/// Which arc a pointer at `at` is on.
fn arc_at(arcs: &[f32], bounds: Bounds<Pixels>, at: Pt<Pixels>) -> Option<usize> {
    let centre = bounds.center();
    let scale = f32::from(bounds.size.width) / 160.0;
    let (x, y) = (f32::from(at.x - centre.x), f32::from(at.y - centre.y));
    let distance = x.hypot(y);
    if distance < (RING - 6.0) * scale || distance > (RING + 6.0) * scale {
        return None;
    }
    let turn = (x.atan2(-y) / std::f32::consts::TAU).rem_euclid(1.0);
    let mut from = 0.0;
    arcs.iter().position(|share| {
        let hit = turn >= from && turn < from + share;
        from += share;
        hit
    })
}

/// The growth chart's series and scale.
struct Growth {
    points: Vec<Point>,
    max: f64,
    limited: bool,
    threshold: i64,
    /// What was last drawn from them, and for which place and zoom.
    drawn: RefCell<Option<Rc<Shape>>>,
}

/// The parts of the chart that take the whole history to work out.
struct Shape {
    bounds: Bounds<Pixels>,
    zoom: f32,
    /// Where a dashed rule parts two turns, for those far enough apart to see.
    parts: Vec<f32>,
    /// For rules that crowd: the stretch they cover and how many lie on a px of it.
    tint: Option<(f32, f32, f32)>,
    /// The turns numbered under the plot, and where.
    labels: Vec<(String, f32)>,
    area: Option<gpui::Path>,
    line: Option<gpui::Path>,
    end: Option<Pt<Pixels>>,
}

/// The least room between two turns' rules.
const PART_GAP: f32 = 6.0;
/// Where rules pile up, their tone stops darkening at this many on one px.
const DEEPEST: f32 = 2.6;

impl Growth {
    /// Right edge of the plot in a chart `width` wide.
    fn right(width: f32) -> f32 {
        width - 36.0
    }

    fn x(&self, p: &Point, width: f32) -> f32 {
        let slots = self.points.last().map_or(0, |p| p.slot).max(1);
        4.0 + p.slot as f32 * (Self::right(width) - 4.0) / slots as f32
    }

    fn y(&self, v: i64) -> f32 {
        BASE - (v as f64).min(self.max) as f32 / self.max as f32 * (BASE - TOP)
    }

    /// The reading nearest along x, then along y, a compaction where two meet.
    fn nearest(&self, width: f32, x: f32, y: f32) -> Option<usize> {
        let mut best: Option<(usize, f32, f32)> = None;
        for (i, p) in self.points.iter().enumerate().filter(|(_, p)| p.readable()) {
            let (dx, dy) = ((self.x(p, width) - x).abs(), (self.y(p.v) - y).abs());
            let better = match best {
                None => true,
                Some((_, bx, by)) => {
                    dx < bx || (dx == bx && (dy < by || (dy == by && p.before.is_some())))
                }
            };
            if better {
                best = Some((i, dx, dy));
            }
        }
        best.map(|(i, _, _)| i)
    }

    /// The geometry for a chart at `bounds`, built again only when they, the
    /// zoom or the data change.
    fn shape(&self, bounds: Bounds<Pixels>, zoom: f32) -> Rc<Shape> {
        if let Some(shape) = self.drawn.borrow().as_ref()
            && shape.bounds == bounds
            && shape.zoom == zoom
        {
            return shape.clone();
        }
        let width = f32::from(bounds.size.width) / zoom;
        let at = |x: f32, y: f32| bounds.origin + point(px(x * zoom), px(y * zoom));
        let slots = self.points.last().map_or(0, |p| p.slot).max(1) as f32;
        let step = (Self::right(width) - 4.0) / slots;
        let x = |p: &Point| 4.0 + p.slot as f32 * step;

        // Where each turn's requests start and end along the line.
        let mut spans: Vec<(i64, f32, f32)> = Vec::new();
        for p in self.points.iter().filter(|p| p.req > 0) {
            match spans.last_mut() {
                Some(span) if span.0 == p.turn => span.2 = x(p),
                _ => spans.push((p.turn, x(p), x(p))),
            }
        }
        let mut parts: Vec<f32> = spans
            .windows(2)
            .map(|pair| (pair[0].2 + pair[1].1) / 2.0)
            .collect();
        let tint = match (parts.first(), parts.last()) {
            (Some(&from), Some(&to)) if parts.len() > 1 => {
                let apart = (to - from) / (parts.len() - 1) as f32;
                (apart < PART_GAP).then(|| (from - 0.5, to + 0.5, apart.recip().min(DEEPEST)))
            }
            _ => None,
        };
        if tint.is_some() {
            parts.clear();
        }
        let every = spans.len().div_ceil(6).max(1);
        let labels = spans
            .iter()
            .enumerate()
            .filter(|(i, _)| i % every == 0 || i + 1 == spans.len())
            .map(|(_, (turn, from, to))| {
                let label = if spans.len() <= 4 {
                    format!("Turn {turn}")
                } else {
                    turn.to_string()
                };
                (label, (from + to) / 2.0)
            })
            .collect();

        let all: Vec<(f32, f32)> = self.points.iter().map(|p| (x(p), self.y(p.v))).collect();
        let line: Vec<Pt<Pixels>> = measure::thin(&all, 1.0)
            .into_iter()
            .map(|(x, y)| at(x, y))
            .collect();
        let area = line.first().zip(line.last()).and_then(|(first, end)| {
            let base = at(0.0, BASE).y;
            let mut area = PathBuilder::fill();
            area.move_to(point(first.x, base));
            for p in &line {
                area.line_to(*p);
            }
            area.line_to(point(end.x, base));
            area.close();
            area.build().ok()
        });
        let shape = Rc::new(Shape {
            bounds,
            zoom,
            parts,
            tint,
            labels,
            area,
            end: line.last().copied(),
            line: stroked(px(2.0 * zoom), &line, &[]),
        });
        *self.drawn.borrow_mut() = Some(shape.clone());
        shape
    }

    fn paint(
        &self,
        hover: Option<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t = cx.theme();
        let (hair, warn, msg, page, cross, muted, ink) =
            (t.hair, t.warn, t.c_msg, t.page, t.border_2, t.muted, t.text);
        let zoom = t.zoom();
        let width = f32::from(bounds.size.width) / zoom;
        let at = |x: f32, y: f32| bounds.origin + point(px(x * zoom), px(y * zoom));
        let right = Self::right(width);
        let level = |y: f32, colour, window: &mut Window| {
            let line = Bounds::new(at(4.0, y - 0.5), size(px((right - 4.0) * zoom), px(zoom)));
            window.paint_quad(fill(line, colour));
        };
        level(BASE, hair, window);
        if self.limited {
            level(self.y(self.max as i64), hair, window);
        }
        let tick = (self.threshold > 0).then(|| self.y(self.threshold));
        if let Some(y) = tick {
            let long = (right - 4.0) * zoom;
            dashes(at(4.0, y - 0.5), long, (4.0, 3.0), true, zoom, warn, window);
        }

        let shape = self.shape(bounds, zoom);
        // Crowded dashes line up into bands, drawn as one quad each.
        if let Some((from, to, layers)) = shape.tint {
            let tone = Hsla {
                a: 1.0 - (1.0 - hair.a).powf(layers),
                ..hair
            };
            let mut y = TOP;
            while y < BASE {
                let band = size(px((to - from) * zoom), px((BASE - y).min(2.0) * zoom));
                window.paint_quad(fill(Bounds::new(at(from, y), band), tone));
                y += 5.0;
            }
        }
        for x in &shape.parts {
            dashes(
                at(*x - 0.5, TOP),
                (BASE - TOP) * zoom,
                (2.0, 3.0),
                false,
                zoom,
                hair,
                window,
            );
        }
        let small = Ink {
            mono: true,
            size: 9.0,
            colour: muted,
        };
        for (label, x) in &shape.labels {
            let place = at(*x, BASE + 15.0);
            paint_text(label, &small, Anchor::Middle, place, window, cx);
        }
        if let Some(area) = shape.area.clone() {
            window.paint_path(area, fade(msg, 0.14));
        }
        if let Some(line) = shape.line.clone() {
            window.paint_path(line, msg);
        }
        let (Some(end), Some(last)) = (shape.end, self.points.last()) else {
            return;
        };

        // The labels on the right, the latest value first. One that would sit
        // on a label already placed is left out.
        let mut marks = vec![(
            self.y(last.v),
            k(last.v),
            Ink {
                mono: true,
                size: 10.0,
                colour: ink,
            },
        )];
        if let Some(y) = tick {
            marks.push((
                y,
                k(self.threshold),
                Ink {
                    mono: true,
                    size: 10.0,
                    colour: warn,
                },
            ));
        }
        if self.limited {
            let max = self.max as i64;
            marks.push((
                self.y(max),
                k(max),
                Ink {
                    mono: true,
                    size: 9.0,
                    colour: muted,
                },
            ));
        }
        for (i, (y, label, ink)) in marks.iter().enumerate() {
            if marks[..i].iter().all(|o| (o.0 - y).abs() >= 11.0) {
                let place = at(right + 6.0, y + 3.0);
                paint_text(label, ink, Anchor::Start, place, window, cx);
            }
        }

        let marker = |p: Pt<Pixels>, window: &mut Window| {
            disc(p, px(5.0 * zoom), page, window);
            disc(p, px(3.0 * zoom), msg, window);
        };
        marker(end, window);
        let hovered = hover.and_then(|i| self.points.get(i));
        if let Some(p) = hovered.map(|p| at(self.x(p, width), self.y(p.v))) {
            let rule = Bounds::new(
                point(p.x - px(0.5 * zoom), at(0.0, TOP).y),
                size(px(zoom), px((BASE - TOP) * zoom)),
            );
            window.paint_quad(fill(rule, cross));
            marker(p, window);
        }
    }
}

/// One turn's column of the time chart.
struct Column {
    n: usize,
    cost: TurnCost,
}

fn turn_line(n: usize, c: &TurnCost) -> String {
    let mut bits = vec![format!("Turn {n} took {}", duration(c.ms as f64))];
    if let Some(window) = c.window {
        bits.push(format!("context {}", k(window)));
    }
    if let (Some(cached), Some(input)) = (c.cached, c.input.filter(|n| *n != 0)) {
        bits.push(format!(
            "{}% cached",
            round(cached as f64 / input as f64 * 100.0)
        ));
    }
    bits.push(format!("{} generated", k(c.tokens)));
    if c.tok_per_s > 0.0 {
        bits.push(format!("{} tok/s", round(c.tok_per_s)));
    }
    let requests = if c.requests == 1 {
        "request"
    } else {
        "requests"
    };
    bits.push(format!("{} {requests}", c.requests));
    bits.join(", ")
}

fn bars(columns: Rc<Vec<Column>>) -> impl IntoElement {
    let painted = columns.clone();
    let chart = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let t = cx.theme();
            let (hair, muted, ink, system, msg, tools) =
                (t.hair, t.muted, t.text, t.c_system, t.c_msg, t.c_tools);
            let zoom = t.zoom();
            let width = f32::from(bounds.size.width) / zoom;
            let at = |x: f32, y: f32| bounds.origin + point(px(x * zoom), px(y * zoom));
            let floor = Bounds::new(at(0.0, BARS - 0.5), size(bounds.size.width, px(zoom)));
            window.paint_quad(fill(floor, hair));
            let parts = |c: &TurnCost| {
                [
                    (c.tool_ms.unwrap_or(0), tools),
                    (c.gen_ms.unwrap_or(0), msg),
                    (c.first_ms.unwrap_or(0), system),
                ]
            };
            let peak = painted
                .iter()
                .map(|col| parts(&col.cost).iter().map(|p| p.0).sum::<i64>())
                .max()
                .unwrap_or(0)
                .max(1) as f32;
            let count = painted.len();
            let slot = width / count as f32;
            let w = (slot * 0.62).min(56.0);
            // Every turn is numbered while a bar's slot holds its number.
            let step = ((24.0 / slot).ceil() as usize).max(1);
            let small = Ink {
                mono: true,
                size: 9.0,
                colour: muted,
            };
            let strong = Ink {
                mono: true,
                size: 10.0,
                colour: ink,
            };
            for (i, col) in painted.iter().enumerate() {
                let x = slot * i as f32 + (slot - w) / 2.0;
                let mut top = BARS;
                for (ms, colour) in parts(&col.cost) {
                    if ms <= 0 {
                        continue;
                    }
                    let h = (ms as f32 / peak * (BARS - 18.0)).max(2.0);
                    let rect = Bounds::new(at(x, top - h), size(px(w * zoom), px(h * zoom)));
                    let radius = px(2.0f32.min(h / 2.0) * zoom);
                    window.paint_quad(fill(rect, colour).corner_radii(radius));
                    top -= h + 1.5;
                }
                let middle = x + w / 2.0;
                if count <= 8 {
                    let label = duration(col.cost.ms as f64);
                    paint_text(
                        &label,
                        &strong,
                        Anchor::Middle,
                        at(middle, top - 5.0),
                        window,
                        cx,
                    );
                }
                if (count - 1 - i).is_multiple_of(step) {
                    let label = if count <= 4 {
                        format!("Turn {}", col.n)
                    } else {
                        col.n.to_string()
                    };
                    let place = at(middle, BARS + 14.0);
                    paint_text(&label, &small, Anchor::Middle, place, window, cx);
                }
                if count <= 4 {
                    let window_note = col
                        .cost
                        .window
                        .map_or(String::new(), |w| format!("{} \u{b7} ", k(w)));
                    let label = format!("{window_note}{} req", col.cost.requests);
                    let place = at(middle, BARS + 26.0);
                    paint_text(&label, &small, Anchor::Middle, place, window, cx);
                }
            }
        },
    )
    .size_full();
    // A title over each column, for the figures the drawing has no room for.
    let titles = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(u(BARS))
        .flex()
        .children(columns.iter().enumerate().map(|(i, col)| {
            div().flex().flex_1().justify_center().h_full().child(
                div()
                    .id(("context.turn", i))
                    .w(relative(0.62))
                    .max_w(u(56.0))
                    .h_full()
                    .tooltip(Tooltip::text(turn_line(col.n, &col.cost))),
            )
        }));
    div()
        .relative()
        .w_full()
        .h(u(BARS + 32.0))
        .child(chart)
        .child(titles)
}

fn spark((count, points): &(usize, Rc<Vec<(f32, f32)>>), colour: Hsla) -> AnyElement {
    if *count < 2 {
        return div().into_any_element();
    }
    let points = points.clone();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let line: Vec<Pt<Pixels>> = points
                .iter()
                .map(|(x, y)| {
                    bounds.origin
                        + point(
                            bounds.size.width * (x / 100.0),
                            bounds.size.height * (y / 28.0),
                        )
                })
                .collect();
            stroke(zoomed(1.5, cx), &line, colour, window);
        },
    )
    .w_full()
    .h(u(28.0))
    .into_any_element()
}

/// A figure card: its name, a small picture of it, the figure, a note.
fn card(label: &'static str, picture: AnyElement, figure: String, note: String, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap(u(6.0))
        .min_w_0()
        .pt(u(9.0))
        .px(u(10.0))
        .pb(u(10.0))
        .border(u(1.0))
        .border_color(t.card_edge)
        .rounded(u(8.0))
        .bg(t.card)
        .child(text(11.0).text_color(t.muted).child(label))
        .child(div().flex().items_center().h(u(28.0)).child(picture))
        .child(
            text(13.5)
                .mono(cx)
                .font_weight(gpui::FontWeight::MEDIUM)
                .whitespace_nowrap()
                .child(figure),
        )
        .child(
            text(10.5)
                .mt(u(-4.0))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(t.muted)
                .child(note),
        )
}

/// What the panel reads the whole history for. Built once per change to it, so
/// that a frame costs the same however long the session is.
struct Data {
    compactions: usize,
    /// The agent and model of the latest reply.
    last: (Option<String>, Option<String>),
    windows: Vec<measure::Window>,
    growth: Option<Rc<Growth>>,
    figures: Option<Figures>,
    timed: Rc<Vec<Column>>,
}

/// The figures under "This session".
struct Figures {
    sums: Sums,
    turns: usize,
    asked: usize,
    steps: usize,
    /// How many requests gave a speed, and the line through them.
    rates: (usize, Rc<Vec<(f32, f32)>>),
    firsts: (usize, Rc<Vec<(f32, f32)>>),
    /// The requests of each of the latest turns.
    recent: Vec<i64>,
}

fn sparked(values: &[f64]) -> (usize, Rc<Vec<(f32, f32)>>) {
    let line = if values.len() < 2 {
        Vec::new()
    } else {
        measure::spark(values)
    };
    (values.len(), Rc::new(line))
}

pub struct ContextPanel {
    /// None once the session or the settings have changed.
    data: Option<Rc<Data>>,
    /// The chart of the last data, kept while its series stays the same.
    charted: Option<Rc<Growth>>,
    store: Store,
    scroll: ScrollHandle,
    /// The column's width in CSS px, as last laid out.
    width: Rc<Cell<f32>>,
    /// The growth chart's reading under the pointer.
    pub(crate) hover: Option<usize>,
    /// The ring's arc under the pointer.
    pub(crate) arc: Option<usize>,
    gauge: Rc<Cell<Bounds<Pixels>>>,
}

impl ContextPanel {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store.session, |this: &mut Self, _, cx| {
            this.data = None;
            cx.notify();
        })
        .detach();
        cx.observe(&store.app, |this: &mut Self, _, cx| {
            this.data = None;
            cx.notify();
        })
        .detach();
        ContextPanel {
            data: None,
            charted: None,
            store,
            scroll: ScrollHandle::new(),
            // The dock's 460 less its edge and the column's padding.
            width: Rc::new(Cell::new(427.0)),
            hover: None,
            arc: None,
            gauge: Rc::default(),
        }
    }

    /// The ring and the figures beside it, then the parts.
    fn window(&self, data: &Data, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let session = self.store.session.read(cx);
        let usage = session.usage.clone();
        let held = session.context_use();
        let compact_at = self
            .store
            .app
            .read(cx)
            .config
            .as_ref()
            .map_or(0.8, |c| c.compact_at);
        let compactions = data.compactions;
        let last = data.last.clone();
        let ticked = held.limited && compact_at > 0.0 && compact_at < 1.0;
        let threshold = if ticked {
            round(usage.n_ctx as f64 * compact_at)
        } else {
            0
        };
        // The parts are measured against the whole window, so the rest of the
        // ring is what is free. Without a window they are shares of the fill.
        let whole = if held.limited { usage.n_ctx } else { held.fill };
        let part = |n: i64| {
            if whole > 0 {
                n as f32 / whole as f32
            } else {
                0.0
            }
        };
        let rows: Vec<(&str, Seg, i64, bool)> = usage.breakdown.map_or_else(Vec::new, |p| {
            vec![
                ("System prompt", Seg::System, p.system, true),
                ("Agents", Seg::Agents, p.rules, true),
                ("Tools", Seg::Tools, p.tools, true),
                ("Messages", Seg::Messages, p.messages, false),
            ]
        });
        let arcs: Vec<Band> = if usage.breakdown.is_some() {
            rows.iter()
                .map(|&(label, seg, n, about)| Band {
                    seg,
                    label: format!("{label}, {}", estimate(n, about)).into(),
                    share: part(n),
                })
                .collect()
        } else {
            vec![Band {
                seg: Seg::Plain,
                label: format!("{} tokens", k(held.fill)).into(),
                share: if held.limited {
                    (held.ratio as f32).min(1.0)
                } else {
                    1.0
                },
            }]
        };

        let shares: Vec<f32> = arcs.iter().map(|a| a.share).collect();
        let drawn: Vec<(Hsla, f32)> = arcs
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let id = ("context.arc", i).into();
                let share = transition::number(&id, "share", a.share, ARC, window, cx);
                (a.seg.colour(cx), share)
            })
            .collect();
        let t = cx.theme();
        let (muted, ink, ink_2, hair, warn) = (t.muted, t.text, t.text_2, t.hair, t.warn);
        let big_ink = match level(held.ratio) {
            Level::Warn => t.warn,
            Level::Crit => t.crit,
            Level::Ok => t.text,
        };

        let bounds = self.gauge.clone();
        let seen = bounds.clone();
        let hovered = self.arc.and_then(|i| arcs.get(i)).map(|a| a.label.clone());
        let ring = div()
            .id("context.gauge")
            .debug_selector(|| "context.gauge".into())
            .relative()
            .flex_shrink_0()
            .child(gauge(Gauge {
                arcs: drawn,
                tick: ticked.then_some(compact_at as f32),
                big: if held.limited {
                    format!("{}%", held.percent)
                } else {
                    k(held.fill)
                },
                big_ink,
                small: if held.limited {
                    format!("of {}", k(usage.n_ctx))
                } else {
                    "tokens".into()
                },
            }))
            .child(
                canvas(move |b, _, _| seen.set(b), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let over = arc_at(&shares, bounds.get(), e.position);
                if this.arc != over {
                    this.arc = over;
                    cx.notify();
                }
            }))
            .when_some(hovered, |d, label| d.tooltip(Tooltip::text(label)));

        let stat = |mark: Div, name: &'static str, value: String, last: bool, cx: &App| {
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(u(10.0))
                .when(!last, |d| d.pb(u(10.0)).border_b(u(1.0)).border_color(hair))
                .child(
                    // The label hangs lower than the figure, as their baselines set it.
                    text(12.0)
                        .flex()
                        .items_center()
                        .gap(u(7.0))
                        .mt(u(if name.starts_with("Compacts") {
                            1.5
                        } else {
                            3.5
                        }))
                        .text_color(ink_2)
                        .child(mark)
                        .child(name),
                )
                .child(text(15.0).mono(cx).text_color(ink).child(value))
        };
        let mut stats = vec![(dot(Seg::Messages.colour(cx)), "Used", k(held.fill))];
        if held.limited {
            let free = dot(cx.theme().surface_2)
                .border(u(1.0))
                .border_color(cx.theme().border_2);
            stats.push((free, "Free", k((usage.n_ctx - held.fill).max(0))));
        }
        if threshold > 0 {
            let glyph = div()
                .flex_shrink_0()
                .w(u(3.0))
                .h(u(11.0))
                .mx(u(2.0))
                .rounded_full()
                .bg(warn);
            let (name, n) = if threshold > held.fill {
                ("Compacts in", threshold - held.fill)
            } else {
                ("Compacts at", threshold)
            };
            stats.push((glyph, name, k(n)));
        }
        let count = stats.len();
        let stats = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(u(10.0))
            .children(
                stats
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mark, name, value))| stat(mark, name, value, i + 1 == count, cx)),
            );

        let compacted = match compactions {
            0 => "Never compacted".to_owned(),
            1 => "Compacted once".to_owned(),
            n => format!("Compacted {n} times"),
        };
        let who = div()
            .flex()
            .font_weight(gpui::FontWeight::NORMAL)
            .items_baseline()
            .gap(u(8.0))
            .min_w_0()
            .children(
                last.0
                    .filter(|a| !a.is_empty())
                    .map(|a| div().medium().text_color(ink).child(a)),
            )
            .children(last.1.filter(|m| !m.is_empty()).map(|m| {
                div()
                    .font_family(theme::SANS)
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(m)
            }));
        let head = heading(who, div().child(compacted), cx)
            .text_size(u(13.0))
            .line_height(u(19.5))
            .mb(u(14.0));

        let parts = (!rows.is_empty()).then(|| {
            let cell = |&(label, seg, n, about): &(&str, Seg, i64, bool), cx: &App| {
                text(12.0)
                    .flex()
                    .items_center()
                    .gap(u(7.0))
                    .min_w_0()
                    .text_color(ink_2)
                    .child(dot(seg.colour(cx)))
                    .child(div().min_w_0().child(label.to_owned()))
                    .child(num(estimate(n, about), cx).ml_auto().text_color(muted))
                    .child(
                        num(format!("{:.1}%", f64::from(part(n)) * 100.0), cx)
                            .flex()
                            .justify_end()
                            .w(u(40.0))
                            .text_color(muted),
                    )
            };
            div()
                .grid()
                .grid_cols(2)
                .gap_y(u(6.0))
                .gap_x(u(18.0))
                .mt(u(16.0))
                .children(rows.iter().map(|row| cell(row, cx)))
        });

        div()
            .child(head)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(22.0))
                    .child(ring)
                    .child(stats),
            )
            .children(parts)
    }

    /// Every run keeps its context in a window of its own.
    fn windows(&self, data: &Data, cx: &App) -> Option<Div> {
        let session = self.store.session.read(cx);
        let runs = data.windows.clone();
        if runs.is_empty() {
            return None;
        }
        let fill = session.context_use().fill;
        let subs: i64 = runs.iter().map(|r| r.n).sum();
        let total = fill + subs;
        let t = cx.theme();
        let (muted, ink_2) = (t.muted, t.text_2);

        let mut parts = vec![(Seg::Messages, format!("This session, {}", k(fill)), fill)];
        for (i, run) in runs.iter().enumerate() {
            let label = format!("{}, {}", run.label, k(run.n));
            parts.push((Seg::Lighter(i.min(3) as u8), label, run.n));
        }
        let count = parts.len();
        let split =
            div()
                .flex()
                .gap(u(2.0))
                .h(u(10.0))
                .children(parts.into_iter().enumerate().map(|(i, (seg, label, n))| {
                    share(n as f32, seg.colour(cx))
                        .when(i == 0, |d| d.rounded_l(u(5.0)))
                        .when(i + 1 == count, |d| d.rounded_r(u(5.0)))
                        .id(("context.split", i))
                        .tooltip(Tooltip::text(label))
                }));

        let row = |seg: Seg, name: String, n: i64, of: Option<i64>, sub: bool, cx: &App| {
            text(if sub { 11.5 } else { 12.0 })
                .flex()
                .items_center()
                .gap(u(10.0))
                .py(u(4.0))
                .when(sub, |d| d.pl(u(14.0)))
                .text_color(ink_2)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(u(7.0))
                        .min_w_0()
                        .child(dot(seg.colour(cx)))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(name),
                        ),
                )
                .child(num(k(n), cx).text_color(muted))
                .child(
                    num(
                        of.map_or(String::new(), |of| percent(n as f64, of as f64)),
                        cx,
                    )
                    .flex()
                    .justify_end()
                    .w(u(48.0))
                    .text_color(muted),
                )
        };
        let mut rows = vec![
            row(
                Seg::Messages,
                "This session".into(),
                fill,
                Some(total),
                false,
                cx,
            ),
            row(
                Seg::Agents,
                "Subagents".into(),
                subs,
                Some(total),
                false,
                cx,
            ),
        ];
        for (i, run) in runs.into_iter().enumerate() {
            let seg = Seg::Lighter(i.min(3) as u8);
            rows.push(row(seg, run.label, run.n, None, true, cx));
        }
        Some(
            div()
                .child(heading(div().child("All windows"), num(k(total), cx), cx))
                .child(split)
                .child(div().flex().flex_col().mt(u(12.0)).children(rows)),
        )
    }

    fn data(&mut self, cx: &App) -> Rc<Data> {
        if let Some(data) = &self.data {
            return data.clone();
        }
        let session = self.store.session.read(cx);
        let turns = measure::costs(&session.items);
        let points = measure::growth(&session.items, session.status != TurnStatus::Idle);
        let growth = (points.len() >= 2).then(|| {
            let held = session.context_use();
            let n_ctx = session.usage.n_ctx;
            let compact_at = self
                .store
                .app
                .read(cx)
                .config
                .as_ref()
                .map_or(0.8, |c| c.compact_at);
            let max = if held.limited {
                n_ctx as f64
            } else {
                nice_ceil(points.iter().map(|p| p.v).max().unwrap_or(0) as f64)
            };
            let ticked = held.limited && compact_at > 0.0 && compact_at < 1.0;
            let threshold = if ticked {
                round(n_ctx as f64 * compact_at)
            } else {
                0
            };
            match &self.charted {
                Some(old)
                    if old.points == points
                        && old.max == max
                        && old.limited == held.limited
                        && old.threshold == threshold =>
                {
                    old.clone()
                }
                _ => Rc::new(Growth {
                    points,
                    max,
                    limited: held.limited,
                    threshold,
                    drawn: RefCell::default(),
                }),
            }
        });
        let figures = (!turns.is_empty()).then(|| {
            let (asked, steps) = session.turn_stats();
            let requests = measure::requests(&turns);
            let rates: Vec<f64> = requests
                .iter()
                .filter_map(|r| {
                    let tokens = r.tokens.filter(|n| *n != 0 && r.gen_ms > 0)?;
                    Some(tokens as f64 / (r.gen_ms as f64 / 1000.0))
                })
                .collect();
            let firsts: Vec<f64> = requests
                .iter()
                .filter(|r| r.first_ms > 0)
                .map(|r| r.first_ms as f64)
                .collect();
            let recent = &turns[turns.len().saturating_sub(MOST)..];
            Figures {
                sums: Sums::of(&turns),
                turns: turns.len(),
                asked,
                steps,
                rates: sparked(&rates),
                firsts: sparked(&firsts),
                recent: recent.iter().map(|c| c.requests).collect(),
            }
        });
        // Only the latest are drawn where there are more than fit.
        let mut timed: Vec<Column> = turns
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, c)| c.llm_ms.is_some())
            .take(MOST)
            .map(|(i, c)| Column {
                n: i + 1,
                cost: (*c).clone(),
            })
            .collect();
        timed.reverse();
        let data = Rc::new(Data {
            compactions: session
                .items
                .iter()
                .filter(|i| matches!(i, Item::Compaction(_)))
                .count(),
            last: turns
                .last()
                .map(|c| (c.agent.clone(), c.model.clone()))
                .unwrap_or_default(),
            windows: measure::windows(&session.runs),
            growth,
            figures,
            timed: Rc::new(timed),
        });
        self.charted.clone_from(&data.growth);
        self.data = Some(data.clone());
        data
    }

    fn growth(&self, data: &Data, cx: &mut Context<Self>) -> Option<Div> {
        let growth = data.growth.clone()?;

        let width = self.width.get().max(240.0);
        let tip = self.hover.and_then(|i| growth.points.get(i)).map(|p| {
            let t = cx.theme();
            let x = growth.x(p, width).max(60.0).min(width - 60.0);
            let value = div().mono(cx).text_color(t.text).child(k(p.v));
            let words = match p.before {
                Some(before) => format!("Compacted {} to", k(before)),
                None => format!("Turn {}, request {}", p.turn, p.req),
            };
            let tip = text(11.0)
                .flex()
                .flex_shrink_0()
                .gap(u(3.0))
                .px(u(8.0))
                .py(u(4.0))
                .border(u(1.0))
                .border_color(t.border)
                .rounded(u(6.0))
                .bg(t.surface)
                .text_color(t.text_2)
                .whitespace_nowrap()
                .debug_selector(|| "context.tip".into())
                .child(words)
                .child(value);
            div()
                .absolute()
                .top_0()
                .left(u(x))
                .w_0()
                .flex()
                .justify_center()
                .items_start()
                .child(tip)
        });

        let view = cx.entity();
        let hover = self.hover;
        let painted = growth.clone();
        let chart = canvas(
            |bounds, window, cx| {
                let zoom = cx.theme().zoom();
                let plot = Bounds::new(
                    bounds.origin + point(px(0.0), px(TOP * zoom)),
                    size(bounds.size.width - px(32.0 * zoom), px((BASE - TOP) * zoom)),
                );
                window.insert_hitbox(plot, HitboxBehavior::Normal)
            },
            move |bounds, plot, window, cx| {
                painted.paint(hover, bounds, window, cx);
                track(painted, view, bounds, plot, window);
            },
        )
        .w_full()
        .h(u(H));

        Some(
            div()
                .child(heading(
                    div().child("Growth"),
                    div().child("By request"),
                    cx,
                ))
                .child(
                    div()
                        .relative()
                        .debug_selector(|| "context.growth".into())
                        .child(chart)
                        .children(tip),
                ),
        )
    }

    fn session(&self, data: &Data, cx: &App) -> Option<Div> {
        let figures = data.figures.as_ref()?;
        let (sums, asked, steps) = (&figures.sums, figures.asked, figures.steps);
        let t = cx.theme();
        let (msg, rest, system, tools) = (t.c_msg, t.border, t.c_system, t.c_tools);

        let mut cards = Vec::new();
        if let Some(hit) = sums.hit() {
            cards.push(card(
                "From cache",
                mini([(hit as f32, msg), ((100 - hit) as f32, rest)]).into_any_element(),
                format!("{hit}%"),
                format!("{} of {} input", k(sums.cached.unwrap_or(0)), k(sums.input)),
                cx,
            ));
        }
        if sums.tps() > 0 {
            let note = if figures.rates.0 > 1 {
                "Per request"
            } else {
                "While generating"
            };
            cards.push(card(
                "Speed",
                spark(&figures.rates, msg),
                format!("{} tok/s", sums.tps()),
                note.into(),
                cx,
            ));
        }
        if sums.first_n > 0 {
            let note = if figures.firsts.0 > 1 {
                "Per request"
            } else {
                "Average"
            };
            cards.push(card(
                "First token",
                spark(&figures.firsts, msg),
                duration(sums.first as f64 / sums.first_n as f64),
                note.into(),
                cx,
            ));
        }
        let total = sums.input + sums.output;
        cards.push(card(
            "Generated",
            mini([(sums.output.max(1) as f32, msg), (sums.input as f32, rest)]).into_any_element(),
            k(sums.output),
            format!(
                "{}% of {} tokens",
                if total > 0 {
                    format!("{:.1}", sums.output as f64 / total as f64 * 100.0)
                } else {
                    "0".into()
                },
                k(total)
            ),
            cx,
        ));
        let recent = &figures.recent;
        let most = recent.iter().copied().max().unwrap_or(0).max(1);
        let columns = div()
            .id("context.requests")
            .flex()
            .items_end()
            .gap(u(2.0))
            .w_full()
            .h(u(22.0))
            .tooltip(Tooltip::text("Requests by turn"))
            .children(recent.iter().map(|&requests| {
                div()
                    .flex_1()
                    .max_w(u(8.0))
                    .min_h(u(3.0))
                    .h(relative(requests as f32 / most as f32))
                    .rounded(u(2.0))
                    .bg(msg)
            }));
        let over = if figures.turns == 1 { "turn" } else { "turns" };
        cards.push(card(
            "Requests",
            columns.into_any_element(),
            sums.requests.to_string(),
            format!("Over {} {over}", figures.turns),
            cx,
        ));
        let spent = sums.first + sums.gen_ms + sums.tool;
        if sums.timed && spent > 0 {
            let title = format!(
                "Waiting {}, generating {}, tools {}",
                duration(sums.first as f64),
                duration(sums.gen_ms as f64),
                duration(sums.tool as f64)
            );
            let picture = mini([
                (sums.first as f32, system),
                (sums.gen_ms as f32, msg),
                (sums.tool as f32, tools),
            ])
            .id("context.took")
            .tooltip(Tooltip::text(title));
            cards.push(card(
                "Took",
                picture.into_any_element(),
                duration(sums.ms as f64),
                format!(
                    "{}% in tools",
                    round(sums.tool as f64 / spent as f64 * 100.0)
                ),
                cx,
            ));
        }

        // As many 118 px columns as fit, 6 apart.
        let columns = (((self.width.get() + 6.0) / 124.0).floor() as u16).max(1);
        let noun = if asked == 1 { "turn" } else { "turns" };
        Some(
            div()
                .child(heading(
                    div().child("This session"),
                    div().child(format!("{asked} {noun}, {steps} steps")),
                    cx,
                ))
                .child(div().grid().grid_cols(columns).gap(u(6.0)).children(cards)),
        )
    }

    fn timing(&self, data: &Data, cx: &App) -> Option<Div> {
        let figures = data.figures.as_ref()?;
        let (sums, timed) = (&figures.sums, data.timed.clone());
        if timed.is_empty() {
            return None;
        }
        let note = if timed.len() < figures.turns {
            format!("Last {} turns", timed.len())
        } else {
            duration(sums.ms as f64)
        };
        let t = cx.theme();
        let (muted, ink_2) = (t.muted, t.text_2);
        let entry = |seg: Seg, name: &'static str, ms: i64, cx: &App| {
            div()
                .flex()
                .items_center()
                .gap(u(6.0))
                .child(dot(seg.colour(cx)))
                .child(name)
                .child(num(duration(ms as f64), cx).text_color(muted))
        };
        Some(
            div()
                .child(heading(div().child("Time by turn"), num(note, cx), cx))
                .child(bars(timed))
                .child(
                    text(11.5)
                        .flex()
                        .flex_wrap()
                        .gap_y(u(4.0))
                        .gap_x(u(14.0))
                        .mt(u(10.0))
                        .text_color(ink_2)
                        .child(entry(
                            Seg::System,
                            "Waiting for the first token",
                            sums.first,
                            cx,
                        ))
                        .child(entry(Seg::Messages, "Generating", sums.gen_ms, cx))
                        .child(entry(Seg::Tools, "Tools", sums.tool, cx)),
                ),
        )
    }

    fn foot(&self, cx: &mut Context<Self>) -> Div {
        let session = self.store.session.read(cx);
        let running = session.status != TurnStatus::Idle;
        let can = session.usage.compactable == Some(true);
        let off = running || !can;
        let t = cx.theme();
        let (hair, border, ink_2, ink, hover) = (t.hair, t.border, t.text_2, t.text, t.surface_2);
        let button = text(12.5)
            .id("context.compact")
            .debug_selector(|| "context.compact".into())
            .flex()
            .items_center()
            .justify_center()
            .gap(u(6.0))
            .w_full()
            .px(u(10.0))
            .py(u(7.0))
            .border(u(1.0))
            .border_color(border)
            .rounded(u(8.0))
            .text_color(ink_2)
            .child(Icon::ArrowsIn.size(15.0))
            .child("Compact now");
        let button = if off {
            button.opacity(0.5).when(!running, |d| {
                d.tooltip(Tooltip::text("Not enough content to compact yet"))
            })
        } else {
            button
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(ink))
                .tab_index(0)
                .on_click(cx.listener(|this, _, _, cx| this.store.compact(cx)))
        };
        div()
            .flex_shrink_0()
            .px(u(16.0))
            .py(u(10.0))
            .border_t(u(1.0))
            .border_color(hair)
            .child(button)
    }
}

/// Follows the pointer over the growth chart's plot.
fn track(
    growth: Rc<Growth>,
    view: Entity<ContextPanel>,
    bounds: Bounds<Pixels>,
    plot: gpui::Hitbox,
    window: &mut Window,
) {
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let over = plot.is_hovered(window).then(|| {
            let zoom = cx.theme().zoom();
            let at = e.position - bounds.origin;
            let width = f32::from(bounds.size.width) / zoom;
            growth.nearest(width, f32::from(at.x) / zoom, f32::from(at.y) / zoom)
        });
        let over = over.flatten();
        view.update(cx, |this, cx| {
            if this.hover != over {
                this.hover = over;
                cx.notify();
            }
        });
    });
}

impl Render for ContextPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.store.session.read(cx).context_use().measured {
            return chrome::empty(
                "Not measured",
                Icon::ChartPie,
                "Nothing measured yet",
                "How the context fills, and what each turn cost, shows here once the first message has gone.",
                cx,
            );
        }
        let data = self.data(cx);
        let head = self.window(&data, window, cx);
        let windows = self.windows(&data, cx);
        let growth = self.growth(&data, cx);
        let session = self.session(&data, cx);
        let timing = self.timing(&data, cx);

        // The charts and cards are laid out from the column's width.
        let (width, view) = (self.width.clone(), cx.entity_id());
        let measure = canvas(
            move |bounds, _, cx| {
                let now = f32::from(bounds.size.width) / cx.theme().zoom();
                if (width.get() - now).abs() > 0.5 {
                    width.set(now);
                    cx.defer(move |cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h(px(0.0));

        let sections = [Some(head), windows, growth, session, timing];
        let column = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .pt(u(18.0))
            .px(u(16.0))
            .pb(u(22.0))
            .child(measure)
            .children(
                sections
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, s)| s.flex_shrink_0().when(i > 0, |d| d.mt(u(26.0)))),
            );
        chrome::section(cx)
            .child(
                div().flex_1().min_h_0().child(
                    Scroll::new("context.scroll")
                        .handle(&self.scroll)
                        .child(column),
                ),
            )
            .child(self.foot(cx))
    }
}
