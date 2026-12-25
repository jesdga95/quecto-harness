//! The element that paints a document: only the rows inside the window are
//! shaped, and the gutter can hold still while the code moves sideways.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Element, ElementId,
    Entity, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ShapedLine, Style, TextAlign, TextRun, Window, fill, point, px, relative, size,
};
use text_highlight::Token;
use theme::{ActiveTheme as _, Tokens, fade};

use crate::doc::{Doc, Kind, TAB, columns};
use crate::select::{register, scope_of};
use text::TextId;

/// What stands before the code.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Gutter {
    None,
    /// A 40px number column, then a 22px column for the sign.
    Diff,
    /// Right aligned numbers in a padded column with a rule after it, which
    /// holds its place while the code scrolls sideways.
    Numbers {
        left: f32,
        right: f32,
        bg: Hsla,
    },
    /// A plus or minus before the line.
    Sign,
}

/// A log's note and its rule.
#[derive(Clone, Copy)]
pub(crate) struct CutLook {
    pub ink: Hsla,
    /// The underlined last two words.
    pub link: Hsla,
    pub rule: Hsla,
}

/// A note's line, and the space around its rule.
const CUT_LINE: f32 = 11.5 * 1.7;
const CUT_HEIGHT: f32 = CUT_LINE + 13.0;

/// How a block sets its rows. Lengths are CSS pixels.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub size: f32,
    pub line: f32,
    pub ink: Hsla,
    /// Room around the code: top, right, bottom, left.
    pub pad: [f32; 4],
    pub gutter: Gutter,
    pub wrap: bool,
    /// How many leading rows are a command line, and their ink.
    pub prompt: (usize, Hsla),
    /// The fold row drawn as a note above a log, with a dashed rule under it.
    pub cut: Option<CutLook>,
    /// Padding left, above and below a foot row, and its text size.
    pub foot: (f32, f32, f32, f32),
    /// The bottom padding stands between the code and the foot, not after it.
    pub pad_before_foot: bool,
    /// The row a file link named, marked across the code.
    pub mark: Option<usize>,
}

impl Look {
    pub(crate) fn new(size: f32, line: f32, ink: Hsla) -> Look {
        Look {
            size,
            line,
            ink,
            pad: [0.0; 4],
            gutter: Gutter::None,
            wrap: false,
            prompt: (0, ink),
            cut: None,
            foot: (0.0, 0.0, 0.0, 11.0),
            pad_before_foot: false,
            mark: None,
        }
    }
}

pub(crate) type HunkActions = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
pub(crate) type OnFold = Rc<dyn Fn(&mut Window, &mut App)>;

/// A stretch of one row on one visual line.
#[derive(Clone, Copy)]
struct Seg {
    row: u32,
    from: u32,
    to: u32,
}

/// Where every line stands, kept while the document and width do not change.
struct Lines {
    key: (u64, usize, u32, bool),
    segs: Vec<Seg>,
    /// The top of each line, then the foot of the last.
    tops: Vec<f32>,
    height: f32,
    /// Where the code ends and any foot begins.
    code_end: f32,
    /// The width the widest row needs.
    width: f32,
    advance: f32,
    gutter: f32,
}

pub(crate) struct PaneState {
    lines: Option<Rc<Lines>>,
    doc: Arc<Doc>,
    hovered: Option<usize>,
}

pub(crate) struct Pane {
    id: ElementId,
    doc: Arc<Doc>,
    look: Look,
    actions: Option<HunkActions>,
    on_fold: Option<OnFold>,
}

impl Pane {
    pub(crate) fn new(id: ElementId, doc: Arc<Doc>, look: Look) -> Pane {
        Pane {
            id,
            doc,
            look,
            actions: None,
            on_fold: None,
        }
    }

    pub(crate) fn actions(mut self, actions: Option<HunkActions>) -> Pane {
        self.actions = actions;
        self
    }

    /// The scope its lines select in, for the box put around it.
    pub(crate) fn scope(&self) -> u32 {
        scope_of(&self.id)
    }

    pub(crate) fn on_fold(mut self, f: Option<OnFold>) -> Pane {
        self.on_fold = f;
        self
    }
}

/// A line as it is drawn: tabs reach the next eighth column, and the colour
/// ranges follow.
fn drawn(
    text: &str,
    spans: &[(Range<usize>, Token)],
    from: usize,
    to: usize,
) -> (String, Vec<(Range<usize>, Token)>) {
    let mut out = String::with_capacity(to - from);
    let mut at_col = 0;
    let mut map = Vec::new();
    let tabbed = text[from..to].contains('\t');
    if tabbed {
        for (i, c) in text[from..to].char_indices() {
            map.push((from + i, out.len()));
            if c == '\t' {
                let n = TAB - at_col % TAB;
                out.extend(std::iter::repeat_n(' ', n));
                at_col += n;
            } else {
                out.push(c);
                at_col += 1;
            }
        }
        map.push((to, out.len()));
    } else {
        out.push_str(&text[from..to]);
    }
    let place = |at: usize| {
        let at = at.clamp(from, to);
        if !tabbed {
            return at - from;
        }
        map[map.partition_point(|m| m.0 < at).min(map.len() - 1)].1
    };
    let spans = spans
        .iter()
        .filter(|(r, _)| r.start < to && r.end > from)
        .map(|(r, t)| (place(r.start)..place(r.end), *t))
        .filter(|(r, _)| !r.is_empty())
        .collect();
    (out, spans)
}

/// Where `white-space: pre-wrap` with `word-break: break-word` cuts a row.
fn wrap(text: &str, room: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut col = 0;
    // The end of the last run of spaces, where the line may be cut.
    let mut cut = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let wide = match c {
            '\t' => TAB - col % TAB,
            _ => columns(c.encode_utf8(&mut [0; 4])),
        };
        // Spaces hang past the edge rather than wrapping.
        if col + wide > room && c != ' ' && c != '\t' && i > start {
            let at = cut.filter(|&at| at > start).unwrap_or(i);
            out.push((start, at));
            start = at;
            col = columns(&text[start..i]);
            cut = None;
        }
        col += wide;
        if (c == ' ' || c == '\t') && chars.peek().is_some_and(|n| n.1 != ' ' && n.1 != '\t') {
            cut = Some(i + 1);
        }
    }
    out.push((start, text.len()));
    out
}

fn token_ink(token: Token, t: &Tokens) -> (Hsla, FontStyle) {
    let ink = match token {
        Token::Keyword => t.hl_key,
        Token::Str => t.hl_str,
        Token::Number => t.hl_num,
        Token::Type => t.hl_type,
        Token::Function => t.hl_fn,
        Token::Comment => return (t.hl_com, FontStyle::Italic),
        Token::Addition => t.ok,
        Token::Deletion => t.crit,
    };
    (ink, FontStyle::Normal)
}

/// A log's note: muted, with the words that open the log underlined.
fn shape_cut(text: &str, size: Pixels, cut: &CutLook, window: &mut Window, cx: &App) -> ShapedLine {
    let at = text.rmatch_indices(' ').nth(1).map_or(0, |(i, _)| i + 1);
    let run = |len: usize, color: Hsla, underline: bool| TextRun {
        len,
        font: gpui::font(cx.theme().mono()),
        color,
        background_color: None,
        underline: underline.then(|| gpui::UnderlineStyle {
            thickness: px(1.0),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: None,
    };
    let runs = [
        run(at, cut.ink, false),
        run(text.len() - at, cut.link, true),
    ];
    window
        .text_system()
        .shape_line(text.to_owned().into(), size, &runs, None)
}

/// Shapes a mono line at `size` window pixels.
fn shape(
    text: String,
    size: Pixels,
    ink: Hsla,
    weight: FontWeight,
    spans: &[(Range<usize>, Token)],
    window: &mut Window,
    cx: &App,
) -> ShapedLine {
    let mut base = gpui::font(cx.theme().mono());
    base.weight = weight;
    let run = |len: usize, color: Hsla, style: FontStyle| {
        let mut font = base.clone();
        font.style = style;
        TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for (range, token) in spans {
        if range.start < at || range.end > text.len() {
            continue;
        }
        if range.start > at {
            runs.push(run(range.start - at, ink, FontStyle::Normal));
        }
        let (color, style) = token_ink(*token, cx.theme());
        runs.push(run(range.len(), color, style));
        at = range.end;
    }
    if at < text.len() {
        runs.push(run(text.len() - at, ink, FontStyle::Normal));
    }
    window
        .text_system()
        .shape_line(text.into(), size, &runs, None)
}

impl Look {
    fn row_height(&self, kind: Kind, actions: bool) -> f32 {
        match kind {
            Kind::Hunk(_) if actions => 26.0,
            Kind::Hunk(_) => 22.5,
            Kind::Fold if self.cut.is_some() => CUT_HEIGHT,
            Kind::Foot => self.foot.1 + self.foot.3 * 1.5 + self.foot.2,
            _ => self.line,
        }
    }

    /// The width before the code, for numbers of `digits` digits.
    fn gutter_width(&self, digits: usize, advance: f32) -> f32 {
        match self.gutter {
            Gutter::None => 0.0,
            Gutter::Diff => 62.0,
            // One pixel for the rule.
            Gutter::Numbers { left, right, .. } => left + digits as f32 * advance + right + 1.0,
            Gutter::Sign => advance + 8.0,
        }
    }

    /// Lays the rows out for `room` columns, zero meaning no wrapping.
    fn lines(
        &self,
        doc: &Doc,
        actions: bool,
        room: usize,
        zoom: f32,
        window: &mut Window,
        cx: &App,
    ) -> Lines {
        let advance = {
            let font = gpui::font(cx.theme().mono());
            let id = window.text_system().resolve_font(&font);
            let size = px(self.size * zoom);
            window
                .text_system()
                .ch_advance(id, size)
                .map_or(self.size * 0.6, |a| f32::from(a) / zoom)
        };
        let mut segs = Vec::with_capacity(doc.rows().len());
        let mut tops = Vec::with_capacity(doc.rows().len() + 1);
        let mut y = self.pad[0];
        let mut code_end = None;
        for (i, row) in doc.rows().iter().enumerate() {
            if self.pad_before_foot && row.kind == Kind::Foot && code_end.is_none() {
                y += self.pad[2];
                code_end = Some(y);
            }
            let height = self.row_height(row.kind, actions);
            let mut push = |from: usize, to: usize| {
                segs.push(Seg {
                    row: i as u32,
                    from: from as u32,
                    to: to as u32,
                });
                tops.push(y);
                y += height;
            };
            if room > 0 && columns(&row.text) > room {
                for (from, to) in wrap(&row.text, room) {
                    push(from, to);
                }
            } else {
                push(0, row.text.len());
            }
        }
        tops.push(y);
        let height = if code_end.is_some() {
            y
        } else {
            y + self.pad[2]
        };
        let gutter = self.gutter_width(doc.digits, advance);
        let width = if self.wrap {
            0.0
        } else {
            let widest = doc.rows().get(doc.widest).map_or(0.0, |r| {
                let (text, _) = drawn(&r.text, &[], 0, r.text.len());
                let line = shape(
                    text,
                    px(self.size * zoom),
                    self.ink,
                    FontWeight::NORMAL,
                    &[],
                    window,
                    cx,
                );
                f32::from(line.width) / zoom
            });
            gutter + self.pad[3] + widest + self.pad[1]
        };
        Lines {
            key: (doc.id(), room, zoom.to_bits(), actions),
            segs,
            tops,
            height,
            code_end: code_end.unwrap_or(height),
            width,
            advance,
            gutter,
        }
    }
}

pub(crate) struct Prepaint {
    hitbox: Hitbox,
    lines: Rc<Lines>,
    actions: Vec<AnyElement>,
}

impl Element for Pane {
    type RequestLayoutState = Entity<PaneState>;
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
    ) -> (LayoutId, Entity<PaneState>) {
        if self.doc.claim_colouring() {
            let doc = self.doc.clone();
            let work = cx.background_spawn(async move { doc.colour_now() });
            cx.spawn(async move |cx| {
                work.await;
                cx.update(|cx| cx.refresh_windows());
            })
            .detach();
        }
        let doc = self.doc.clone();
        let state = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "pane".into()),
            cx,
            move |_, _| PaneState {
                lines: None,
                doc,
                hovered: None,
            },
        );
        if state.read(cx).doc.id() != self.doc.id() {
            let doc = self.doc.clone();
            state.update(cx, |s, _| s.doc = doc);
        }

        let zoom = cx.theme().zoom();
        let look = self.look;
        let actions = self.actions.is_some();
        let doc = self.doc.clone();
        let held = state.clone();
        let fresh = move |room: usize, window: &mut Window, cx: &mut App| {
            let key = (doc.id(), room, zoom.to_bits(), actions);
            if let Some(lines) = held.read(cx).lines.as_ref().filter(|l| l.key == key) {
                return lines.clone();
            }
            let lines = Rc::new(look.lines(&doc, actions, room, zoom, window, cx));
            held.update(cx, |s, _| s.lines = Some(lines.clone()));
            lines
        };

        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.flex_shrink = 0.0;
        let id = if look.wrap {
            window.request_measured_layout(style, move |known, available, window, cx| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(w) => w,
                    _ => px(600.0 * zoom),
                });
                let lines = fresh(0, window, cx);
                let inner = f32::from(width) / zoom - lines.gutter - look.pad[1] - look.pad[3];
                let room = ((inner / lines.advance) + 0.01).max(1.0) as usize;
                let lines = fresh(room, window, cx);
                size(width, px(lines.height * zoom))
            })
        } else {
            let lines = fresh(0, window, cx);
            style.size.height = px(lines.height * zoom).into();
            style.min_size.width = px(lines.width * zoom).into();
            window.request_layout(style, None, cx)
        };
        (id, state)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Entity<PaneState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let zoom = cx.theme().zoom();
        let lines = state.read(cx).lines.clone().unwrap_or_else(|| {
            Rc::new(
                self.look
                    .lines(&self.doc, self.actions.is_some(), 0, zoom, window, cx),
            )
        });
        let mut actions = Vec::new();
        if let Some(build) = self.actions.clone() {
            let mask = window.content_mask().bounds;
            let mouse = window.mouse_position();
            if let Some(i) = line_at(&lines, bounds, mouse, zoom)
                && mask.contains(&mouse)
                && let Kind::Hunk(h) = self.doc.rows()[lines.segs[i].row as usize].kind
            {
                let mut element = build(h, window, cx);
                let space = size(AvailableSpace::MaxContent, AvailableSpace::MinContent);
                let measured = element.layout_as_root(space, window, cx);
                // Held to the visible edge rather than the end of the track.
                let right = mask.right().min(bounds.right()) - px(8.0 * zoom);
                let top = bounds.top() + px(lines.tops[i] * zoom);
                let middle =
                    top + (px((lines.tops[i + 1] - lines.tops[i]) * zoom) - measured.height) / 2.0;
                element.prepaint_at(point(right - measured.width, middle), window, cx);
                actions.push(element);
            }
        }
        Prepaint {
            hitbox,
            lines,
            actions,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Entity<PaneState>,
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lines = prepaint.lines.clone();
        let zoom = cx.theme().zoom();
        let z = |v: f32| px(v * zoom);
        let t: Tokens = **cx.theme();
        let look = self.look;
        let doc = self.doc.clone();
        let mask = window.content_mask().bounds;
        let above = f32::from(mask.top() - bounds.top()) / zoom;
        let below = f32::from(mask.bottom() - bounds.top()) / zoom;
        let count = lines.segs.len();
        let first = lines.tops[1..]
            .partition_point(|&end| end <= above)
            .min(count);
        let last = lines.tops[..count].partition_point(|&top| top < below);

        let (text_id, starts) = register(&self.id, self.scope(), &doc, cx);

        let text_x = bounds.left() + z(lines.gutter + look.pad[3]);
        // The gutter holds to the visible left edge.
        let held = bounds.left().max(mask.left());
        for i in first..last {
            let seg = lines.segs[i];
            let row = &doc.rows()[seg.row as usize];
            let top = bounds.top() + z(lines.tops[i]);
            let height = z(lines.tops[i + 1] - lines.tops[i]);
            let across = Bounds::new(point(bounds.left(), top), size(bounds.size.width, height));
            let background = match row.kind {
                Kind::Added if look.gutter == Gutter::Diff => Some(t.ok_bg),
                Kind::Removed if look.gutter == Gutter::Diff => Some(t.crit_bg),
                Kind::Hunk(_) => Some(t.surface_2),
                _ => None,
            };
            if let Some(background) = background {
                window.paint_quad(fill(across, background));
            }
            if look.mark == Some(seg.row as usize) {
                let start = bounds.left() + z(lines.gutter);
                let band = Bounds::from_corners(point(start, top), across.bottom_right());
                window.paint_quad(fill(band, t.accent_bg));
                let edge = Bounds::new(point(start, top), size(z(3.0), height));
                window.paint_quad(fill(edge, t.accent));
            }
            let paint = |line: &ShapedLine,
                         x: Pixels,
                         height: Pixels,
                         top: Pixels,
                         window: &mut Window,
                         cx: &mut App| {
                // A glyph that will not rasterise leaves its place empty.
                let _ = line.paint(point(x, top), height, TextAlign::Left, None, window, cx);
            };
            match row.kind {
                Kind::Hunk(_) => {
                    let (text, _) = drawn(&row.text, &[], 0, row.text.len());
                    let line = shape(text, z(11.0), t.muted, FontWeight::NORMAL, &[], window, cx);
                    paint(&line, bounds.left() + z(62.0), height, top, window, cx);
                    continue;
                }
                Kind::Foot => {
                    let (left, pad, _, font) = look.foot;
                    let (text, _) = drawn(&row.text, &[], 0, row.text.len());
                    let line = shape(text, z(font), t.muted, FontWeight::NORMAL, &[], window, cx);
                    paint(
                        &line,
                        held + z(left),
                        z(font * 1.5),
                        top + z(pad),
                        window,
                        cx,
                    );
                    continue;
                }
                Kind::Fold if look.cut.is_some() => {
                    let Some(cut) = &look.cut else {
                        continue;
                    };
                    let left = bounds.left() + z(look.pad[3]);
                    let line = shape_cut(&row.text, z(11.5), cut, window, cx);
                    paint(&line, left, z(CUT_LINE), top, window, cx);
                    let end = bounds.right() - z(look.pad[1]);
                    let y = top + z(CUT_LINE + 6.0);
                    let mut x = left;
                    while x < end {
                        let dash = size(z(3.0).min(end - x), z(1.0));
                        window.paint_quad(fill(Bounds::new(point(x, y), dash), cut.rule));
                        x += z(6.0);
                    }
                    continue;
                }
                Kind::Fold => {
                    let hover = across.contains(&window.mouse_position());
                    let ink = if hover { t.text } else { t.muted };
                    let line = shape(
                        row.text.clone(),
                        z(look.size),
                        ink,
                        FontWeight::NORMAL,
                        &[],
                        window,
                        cx,
                    );
                    paint(
                        &line,
                        bounds.left() + z(look.pad[3]),
                        height,
                        top,
                        window,
                        cx,
                    );
                    continue;
                }
                _ => {}
            }
            let ink = match (look.gutter, row.kind) {
                (Gutter::Sign, Kind::Added) => t.ok,
                (Gutter::Sign, Kind::Removed) => t.crit,
                (_, Kind::Prompt) => t.term_prompt,
                (_, Kind::Bad) => t.term_bad,
                (_, Kind::Muted) => t.term_muted,
                _ if (seg.row as usize) < look.prompt.0 => look.prompt.1,
                _ => look.ink,
            };
            let (from, to) = (seg.from as usize, seg.to as usize);
            let (text, spans) = drawn(&row.text, doc.spans(seg.row as usize), from, to);
            let tabbed = row.text[from..to].contains('\t');
            let line = shape(
                text,
                z(look.size),
                ink,
                FontWeight::NORMAL,
                &spans,
                window,
                cx,
            );
            if row.is_code() {
                let start = starts[seg.row as usize] + from;
                let origin = point(text_x, top);
                if tabbed {
                    let cell = Cell {
                        size: z(look.size),
                        advance: z(lines.advance),
                        height,
                    };
                    let part = &row.text[from..to];
                    select_tabbed(text_id, start, part, origin, cell, window, cx);
                } else {
                    text::paint_line(text_id, start, &line, origin, height, window, cx);
                }
            }
            paint(&line, text_x, height, top, window, cx);
            let number = row.number.filter(|_| seg.from == 0);
            match look.gutter {
                Gutter::Diff => {
                    if let Some(n) = number {
                        let line = shape(
                            n.to_string(),
                            z(look.size),
                            fade(t.muted, 0.6),
                            FontWeight::NORMAL,
                            &[],
                            window,
                            cx,
                        );
                        paint(
                            &line,
                            bounds.left() + z(34.0) - line.width,
                            height,
                            top,
                            window,
                            cx,
                        );
                    }
                    let sign = match row.kind {
                        Kind::Added => Some(("+", t.ok)),
                        Kind::Removed => Some(("\u{2212}", t.crit)),
                        _ => None,
                    };
                    if let Some((sign, ink)) = sign {
                        let line = shape(
                            sign.into(),
                            z(look.size),
                            ink,
                            FontWeight::SEMIBOLD,
                            &[],
                            window,
                            cx,
                        );
                        paint(
                            &line,
                            bounds.left() + z(40.0 + 11.0) - line.width / 2.0,
                            height,
                            top,
                            window,
                            cx,
                        );
                    }
                }
                Gutter::Sign => {
                    let sign = match row.kind {
                        Kind::Added => "+",
                        Kind::Removed => "\u{2212}",
                        _ => " ",
                    };
                    if seg.from == 0 {
                        let line = shape(
                            sign.into(),
                            z(look.size),
                            ink,
                            FontWeight::NORMAL,
                            &[],
                            window,
                            cx,
                        );
                        paint(
                            &line,
                            bounds.left() + z(look.pad[3]),
                            height,
                            top,
                            window,
                            cx,
                        );
                    }
                }
                Gutter::Numbers { .. } | Gutter::None => {}
            }
        }

        if let Gutter::Numbers { right, bg, .. } = look.gutter {
            let code_end = bounds.top() + z(lines.code_end);
            let column = Bounds::from_corners(
                point(held, bounds.top()),
                point(held + z(lines.gutter - 1.0), code_end),
            );
            window.paint_quad(fill(column, bg));
            window.paint_quad(fill(
                Bounds::new(
                    point(column.right(), bounds.top()),
                    size(z(1.0), column.size.height),
                ),
                t.hair,
            ));
            for i in first..last {
                let seg = lines.segs[i];
                let Some(n) = doc.rows()[seg.row as usize]
                    .number
                    .filter(|_| seg.from == 0)
                else {
                    continue;
                };
                let line = shape(
                    n.to_string(),
                    z(look.size),
                    t.muted,
                    FontWeight::NORMAL,
                    &[],
                    window,
                    cx,
                );
                let x = column.right() - z(right) - line.width;
                let _ = line.paint(
                    point(x, bounds.top() + z(lines.tops[i])),
                    z(look.line),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        for element in &mut prepaint.actions {
            element.paint(window, cx);
        }
        listen(self, state, &prepaint.hitbox, lines, bounds, window, cx);
    }
}

/// The line under a window position.
fn line_at(lines: &Lines, bounds: Bounds<Pixels>, at: Point<Pixels>, zoom: f32) -> Option<usize> {
    if !bounds.contains(&at) {
        return None;
    }
    let y = f32::from(at.y - bounds.top()) / zoom;
    let i = lines.tops.partition_point(|&top| top <= y).checked_sub(1)?;
    (i < lines.segs.len()).then_some(i)
}

/// What selecting a line needs to know of its cells.
struct Cell {
    size: Pixels,
    advance: Pixels,
    height: Pixels,
}

/// Selects a line with tabs in pieces, so that offsets stay those of the text:
/// each tab is one space as wide as its cells.
fn select_tabbed(
    id: TextId,
    start: usize,
    part: &str,
    origin: Point<Pixels>,
    cell: Cell,
    window: &mut Window,
    cx: &mut App,
) {
    let mut at = 0;
    let mut col = 0;
    for piece in part.split_inclusive('\t') {
        let plain = piece.strip_suffix('\t').unwrap_or(piece);
        let mut put = |text: String, size: Pixels, at: usize, col: usize| {
            let line = shape(
                text,
                size,
                Hsla::default(),
                FontWeight::NORMAL,
                &[],
                window,
                cx,
            );
            let x = origin.x + cell.advance * col as f32;
            let origin = point(x, origin.y);
            text::paint_line(id, start + at, &line, origin, cell.height, window, cx);
        };
        if !plain.is_empty() {
            put(plain.to_string(), cell.size, at, col);
        }
        at += plain.len();
        col += columns(plain);
        if plain.len() < piece.len() {
            let cells = TAB - col % TAB;
            put(" ".into(), cell.size * cells as f32, at, col);
            at += 1;
            col += cells;
        }
    }
}

/// The pointer: a text cursor, the hunk actions under it, and the fold row.
fn listen(
    pane: &Pane,
    state: &Entity<PaneState>,
    hitbox: &Hitbox,
    lines: Rc<Lines>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let zoom = cx.theme().zoom();
    let doc = pane.doc.clone();
    let folded = move |lines: &Lines, at: Point<Pixels>| {
        line_at(lines, bounds, at, zoom)
            .is_some_and(|i| doc.rows()[lines.segs[i].row as usize].kind == Kind::Fold)
    };
    let cursor = if folded(&lines, window.mouse_position()) {
        CursorStyle::PointingHand
    } else {
        CursorStyle::IBeam
    };
    window.set_cursor_style(cursor, hitbox);

    if pane.actions.is_some() || pane.on_fold.is_some() {
        let held = state.clone();
        let found = lines.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let now = line_at(&found, bounds, event.position, zoom);
            if held.read(cx).hovered != now {
                held.update(cx, |s, _| s.hovered = now);
                window.refresh();
            }
        });
    }
    if let Some(on_fold) = pane.on_fold.clone() {
        let hover = hitbox.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hover.is_hovered(window)
                && folded(&lines, event.position)
            {
                on_fold(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_reach_the_next_stop_and_map_back() {
        let (text, spans) = drawn("a\tbc", &[(2..4, Token::Str)], 0, 4);
        assert_eq!(text, "a   bc");
        assert_eq!(spans, vec![(4..6, Token::Str)]);
    }

    #[test]
    fn wrapping_cuts_at_spaces_and_inside_long_words() {
        let cut = |s: &'static str| -> Vec<&'static str> {
            wrap(s, 8).into_iter().map(|(a, b)| &s[a..b]).collect()
        };
        assert_eq!(cut("one two three"), ["one two ", "three"]);
        assert_eq!(cut("abcdefghij kl"), ["abcdefgh", "ij kl"]);
    }
}
