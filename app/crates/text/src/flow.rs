//! Inline layout: mixed styles, pills and boxes on lines that wrap and measure
//! as CSS line boxes do.

use crate::breaks::opportunities;
use crate::display::{Action, Item, Rect, Run};
use crate::style::{Face, Family, Ink};
use gpui::{SharedString, TextRun, WindowTextSystem, px};
use unicode_segmentation::UnicodeSegmentation;

/// Widths are compared with this slack, a layout unit of the browser.
const SLACK: f32 = 1.0 / 64.0;

/// A browser holds lengths in 64ths of a pixel.
pub fn unit(v: f32) -> f32 {
    (v * 64.0).floor() / 64.0
}

#[derive(Clone)]
pub struct Span {
    pub text: String,
    pub face: Face,
    pub ink: Ink,
    pub underline: bool,
    pub strike: bool,
    /// A background behind the text, padded at its two ends.
    pub pill: Option<Ink>,
    pub action: Option<Action>,
    /// Spaces and line breaks are kept as written.
    pub pre: bool,
}

/// A box that sits in a line and is never split.
#[derive(Clone)]
pub struct Atom {
    pub width: f32,
    /// How far the box reaches above and below the baseline.
    pub ascent: f32,
    pub descent: f32,
    /// Items relative to the box's left edge on the baseline.
    pub items: Vec<Item>,
    /// What the box adds to the block's text.
    pub text: String,
}

#[derive(Clone)]
pub enum Inl {
    Text(Span),
    Atom(Atom),
    Break,
}

pub struct Shaper<'a> {
    pub system: &'a WindowTextSystem,
    pub mono: SharedString,
}

impl Shaper<'_> {
    pub fn shape(&self, text: &str, face: &Face) -> gpui::ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: face.font(&self.mono),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.system.shape_line(
            SharedString::from(text.to_string()),
            px(face.size),
            &[run],
            None,
        )
    }

    /// The distances from the baseline to the top and bottom of an inline box
    /// set in `face`: the font's ascent and descent with half the leading
    /// split as the browser splits it.
    pub fn strut(&self, face: &Face) -> (f32, f32) {
        let system = self.system;
        let id = system.resolve_font(&face.font(&self.mono));
        let ascent = f32::from(system.ascent(id, px(face.size))).round();
        let descent = f32::from(system.descent(id, px(face.size))).abs().round();
        let lh = unit(face.line_height);
        let half = ((lh - ascent - descent) / 2.0).floor();
        (ascent + half, lh - ascent - half)
    }
}

/// One stretch of a source span, or an atom.
struct Piece {
    source: usize,
    /// Where the piece sits in the string searched for breaks.
    at: usize,
    len: usize,
    /// Where it sits in the block's text.
    offset: usize,
    line: Option<gpui::ShapedLine>,
    /// The advance to each byte of a text piece, and to its end.
    at_byte: Vec<f32>,
    pad: (f32, f32),
}

impl Piece {
    fn x(&self, byte: usize) -> f32 {
        self.at_byte.get(byte).copied().unwrap_or(0.0)
    }
}

struct Prepared {
    pieces: Vec<Piece>,
    all: String,
    /// Byte ranges of `all` between break opportunities, and whether each ends
    /// its line.
    chunks: Vec<(usize, usize, bool)>,
}

const OBJECT: char = '\u{FFFC}';

/// Where each byte of a shaped line starts, tabulated so that measuring a
/// long word stays linear.
fn advances(line: &gpui::ShapedLine, len: usize) -> Vec<f32> {
    let mut table = vec![f32::NAN; len + 1];
    table[len] = f32::from(line.width);
    for glyph in line
        .runs
        .iter()
        .rev()
        .flat_map(|run| run.glyphs.iter().rev())
    {
        if let Some(x) = table.get_mut(glyph.index) {
            *x = f32::from(glyph.position.x);
        }
    }
    for i in (0..len).rev() {
        if table[i].is_nan() {
            table[i] = table[i + 1];
        }
    }
    table
}

/// Collapses white space, appends the drawn text to `text` and shapes it.
fn prepare(shaper: &Shaper, inls: &[Inl], text: &mut String) -> Prepared {
    let mut pieces = Vec::new();
    let mut all = String::new();
    let mut hard = Vec::new();
    let mut space = true;
    let mut column = 0;
    for (source, inl) in inls.iter().enumerate() {
        match inl {
            Inl::Text(span) if span.pre => {
                for (n, line) in span.text.split('\n').enumerate() {
                    if n > 0 {
                        hard.push(all.len());
                        text.push('\n');
                        column = 0;
                    }
                    let mut drawn = String::with_capacity(line.len());
                    for c in line.chars().filter(|&c| c != '\r') {
                        let wide = if c == '\t' { 8 - column % 8 } else { 1 };
                        drawn.extend(std::iter::repeat_n(if c == '\t' { ' ' } else { c }, wide));
                        column += wide;
                    }
                    if drawn.is_empty() {
                        continue;
                    }
                    let shaped = shaper.shape(&drawn, &span.face);
                    pieces.push(Piece {
                        source,
                        at: all.len(),
                        len: drawn.len(),
                        offset: text.len(),
                        at_byte: advances(&shaped, drawn.len()),
                        line: Some(shaped),
                        pad: (0.0, 0.0),
                    });
                    all.push_str(&drawn);
                    text.push_str(&drawn);
                }
                space = false;
            }
            Inl::Text(span) => {
                let mut drawn = String::with_capacity(span.text.len());
                for c in span.text.chars() {
                    if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                        if !space {
                            drawn.push(' ');
                        }
                        space = true;
                    } else {
                        drawn.push(c);
                        space = false;
                    }
                }
                if drawn.is_empty() {
                    continue;
                }
                let pad = if span.pill.is_some() {
                    span.face.size * 5.0 / 13.0
                } else {
                    0.0
                };
                let line = shaper.shape(&drawn, &span.face);
                pieces.push(Piece {
                    source,
                    at: all.len(),
                    len: drawn.len(),
                    offset: text.len(),
                    at_byte: advances(&line, drawn.len()),
                    line: Some(line),
                    pad: (pad, pad),
                });
                all.push_str(&drawn);
                text.push_str(&drawn);
            }
            Inl::Atom(atom) => {
                pieces.push(Piece {
                    source,
                    at: all.len(),
                    len: OBJECT.len_utf8(),
                    offset: text.len(),
                    line: None,
                    at_byte: Vec::new(),
                    pad: (0.0, 0.0),
                });
                all.push(OBJECT);
                text.push_str(&atom.text);
                space = false;
            }
            Inl::Break => {
                hard.push(all.len());
                text.push('\n');
                space = true;
            }
        }
    }
    let mut cuts = opportunities(&all);
    cuts.push(all.len());
    let mut chunks = Vec::new();
    let mut from = 0;
    let mut hard = hard.into_iter().peekable();
    for cut in cuts {
        while let Some(&at) = hard.peek().filter(|&&at| at <= cut) {
            hard.next();
            chunks.push((from, at, true));
            from = at;
        }
        if cut > from {
            chunks.push((from, cut, false));
            from = cut;
        }
    }
    chunks.extend(hard.map(|at| (at, at, true)));
    Prepared {
        pieces,
        all,
        chunks,
    }
}

impl Prepared {
    /// The piece holding byte `at` of the search string.
    fn piece_at(&self, at: usize) -> usize {
        self.pieces.partition_point(|p| p.at + p.len <= at)
    }

    /// The width of a range, and how much of its end is white space.
    fn measure(&self, inls: &[Inl], from: usize, to: usize) -> (f32, f32) {
        let mut width = 0.0;
        let mut trail = 0.0;
        for piece in &self.pieces[self.piece_at(from)..] {
            if piece.at >= to {
                break;
            }
            let a = from.saturating_sub(piece.at);
            let b = (to - piece.at).min(piece.len);
            match &inls[piece.source] {
                Inl::Atom(atom) => {
                    width += atom.width;
                    trail = 0.0;
                }
                _ => {
                    let w = piece.x(b) - piece.x(a);
                    width += w;
                    if a == 0 {
                        width += piece.pad.0;
                    }
                    if b == piece.len {
                        width += piece.pad.1;
                    }
                    let part = &self.all[piece.at + a..piece.at + b];
                    let kept = part.trim_end_matches(' ').len();
                    if kept == part.len() {
                        trail = 0.0;
                    } else if kept == 0 {
                        trail += w;
                    } else {
                        trail = piece.x(b) - piece.x(a + kept);
                    }
                }
            }
        }
        (width, trail)
    }

    /// The ranges of `all` that make up each line at `width`.
    fn wrap(&self, inls: &[Inl], width: f32) -> Vec<(usize, usize)> {
        let mut lines = Vec::new();
        let (mut from, mut to, mut used) = (0, 0, 0.0);
        for &(a, b, ends) in &self.chunks {
            if ends {
                to = b;
                lines.push((from, to));
                (from, used) = (b, 0.0);
                continue;
            }
            let (w, trail) = self.measure(inls, a, b);
            if used + w - trail > width + SLACK && to > from {
                lines.push((from, to));
                (from, used) = (a, 0.0);
            }
            if used + w - trail > width + SLACK {
                // A word wider than the line is cut between graphemes.
                let mut start = a;
                let mut run = 0.0;
                for (i, g) in self.all[a..b].grapheme_indices(true) {
                    let (gw, gt) = self.measure(inls, a + i, a + i + g.len());
                    if run + gw - gt > width + SLACK && a + i > start {
                        lines.push((start, a + i));
                        (start, run) = (a + i, 0.0);
                    }
                    run += gw;
                }
                (from, used) = (start, run);
            } else {
                used += w;
            }
            to = b;
        }
        if to > from {
            lines.push((from, to));
        }
        lines
    }
}

/// The widest unbreakable part and the width on one line.
pub fn intrinsic(shaper: &Shaper, inls: &[Inl]) -> (f32, f32) {
    let prepared = prepare(shaper, inls, &mut String::new());
    let mut min: f32 = 0.0;
    for &(a, b, _) in &prepared.chunks {
        let (w, trail) = prepared.measure(inls, a, b);
        min = min.max(w - trail);
    }
    let max = prepared
        .wrap(inls, f32::MAX)
        .iter()
        .map(|&(a, b)| {
            let (w, trail) = prepared.measure(inls, a, b);
            w - trail
        })
        .fold(0.0, f32::max);
    (min, max)
}

pub struct Flow {
    pub items: Vec<Item>,
    pub height: f32,
    pub width: f32,
}

/// Lays `inls` out in a box `width` wide whose own font is `strut`.
pub fn flow(shaper: &Shaper, inls: &[Inl], strut: &Face, width: f32, text: &mut String) -> Flow {
    let prepared = prepare(shaper, inls, text);
    let mut lines = prepared.wrap(inls, width);
    if lines.is_empty() {
        lines.push((0, 0));
    }
    let base = shaper.strut(strut);
    let mut struts: Vec<Option<(f32, f32)>> = vec![None; inls.len()];
    let mut out = Flow {
        items: Vec::new(),
        height: 0.0,
        width: 0.0,
    };
    for (from, to) in lines {
        let parts: Vec<(&Piece, usize, usize)> = prepared.pieces[prepared.piece_at(from)..]
            .iter()
            .take_while(|p| p.at < to)
            .map(|p| (p, from.saturating_sub(p.at), (to - p.at).min(p.len)))
            .collect();
        let (mut ascent, mut descent) = base;
        for &(piece, ..) in &parts {
            let (a, d) = match &inls[piece.source] {
                Inl::Atom(atom) => (atom.ascent, atom.descent),
                Inl::Text(span) => {
                    *struts[piece.source].get_or_insert_with(|| shaper.strut(&span.face))
                }
                Inl::Break => continue,
            };
            ascent = ascent.max(a);
            descent = descent.max(d);
        }
        let top = out.height;
        let height = ascent + descent;
        let baseline = top + ascent;
        let mut x = 0.0;
        let last = parts.len().saturating_sub(1);
        for (n, &(piece, a, mut b)) in parts.iter().enumerate() {
            match &inls[piece.source] {
                Inl::Atom(atom) => {
                    for item in &atom.items {
                        let mut item = item.clone();
                        item.shift(x, baseline);
                        match &mut item {
                            Item::Run(run) => {
                                (run.top, run.height) = (top, height);
                                run.range = piece.offset..piece.offset + atom.text.len();
                            }
                            Item::Math {
                                top: t,
                                height: h,
                                range,
                                ..
                            } => {
                                (*t, *h) = (top, height);
                                *range = piece.offset..piece.offset + atom.text.len();
                            }
                            _ => {}
                        }
                        out.items.push(item);
                    }
                    x += atom.width;
                }
                Inl::Text(span) => {
                    let start = piece.at + a;
                    if n == last {
                        let part = &prepared.all[start..piece.at + b];
                        b = a + part.trim_end_matches(' ').len();
                    }
                    if b <= a {
                        continue;
                    }
                    let part = &prepared.all[start..piece.at + b];
                    let line = match &piece.line {
                        Some(line) if a == 0 && b == piece.len => line.clone(),
                        _ => shaper.shape(part, &span.face),
                    };
                    let w = piece.x(b) - piece.x(a);
                    let (left, right) = (
                        if a == 0 { piece.pad.0 } else { 0.0 },
                        if b == piece.len { piece.pad.1 } else { 0.0 },
                    );
                    if let Some(fill) = span.pill {
                        let id = shaper.system.resolve_font(&span.face.font(&shaper.mono));
                        let up = f32::from(shaper.system.ascent(id, px(span.face.size))).round();
                        let down = f32::from(shaper.system.descent(id, px(span.face.size)))
                            .abs()
                            .round();
                        let border = span.face.size / 13.0;
                        out.items.push(Item::Quad {
                            rect: Rect::new(
                                x,
                                baseline - up - border,
                                left + w + right,
                                up + down + 2.0 * border,
                            ),
                            fill: Some(fill),
                            radius: 5.0 * border,
                            border: None,
                        });
                    }
                    x += left;
                    out.items.push(Item::Run(Box::new(Run {
                        x,
                        baseline,
                        width: w,
                        top,
                        height,
                        line,
                        text: SharedString::from(part.to_string()),
                        ink: span.ink,
                        underline: span.underline,
                        strike: span.strike,
                        strong: span.face.strong,
                        italic: span.face.italic,
                        code: span.face.family == Family::Mono,
                        link: match &span.action {
                            Some(Action::Link(url)) => Some(url.clone()),
                            _ => None,
                        },
                        recorded: Some(0.0),
                        range: piece.offset + a..piece.offset + b,
                    })));
                    if let Some(action) = &span.action {
                        out.items.push(Item::Hit {
                            rect: Rect::new(x - left, top, left + w + right, height),
                            action: action.clone(),
                        });
                    }
                    x += w + right;
                }
                Inl::Break => {}
            }
        }
        out.width = out.width.max(x);
        out.height += height;
    }
    out
}
