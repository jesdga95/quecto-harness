//! Block layout: margins that collapse, lists, quotes, tables, code and math,
//! positioned as the browser positions them.

use crate::display::{Action, Icon, Item, Rect, Run};
use crate::flow::{Atom, Flow, Inl, Shaper, Span, flow, intrinsic, unit};
use crate::math::{MathLayout, math};
use crate::style::{Face, Family, Ink};
use gpui::{SharedString, px};
use std::ops::Range;
use std::sync::{Arc, Mutex};
use text_highlight::{Highlighter, Spans, Token};
use text_md::{Block, FileRef, Formula, Inline, List, Style, Table};

/// Which set of sizes text is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Variant {
    /// A reply.
    #[default]
    Reply,
    /// A note between steps, the size of a step.
    Note,
    /// A message a person sent, drawn with [`crate::ProseState::set_plain`].
    Message,
}

/// Everything a layout depends on besides the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub width: f32,
    pub zoom: f32,
    pub mono: SharedString,
    pub variant: Variant,
}

/// What a layout may leave for a background thread to colour.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Defer {
    /// Nothing: it highlights as it goes.
    Nothing,
    /// Code whose grammar is not ready.
    Unready,
    /// Everything not yet highlighted, for a block that is still growing.
    New,
}

/// One top-level block, laid out.
pub struct BlockLayout {
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub height: f32,
    pub items: Vec<Item>,
    /// The block's text as a reader sees it, which `Run::range` indexes.
    pub text: String,
    /// The source of each code block, for its copy button.
    pub codes: Vec<SharedString>,
    /// The parse state of each code block, which may still grow.
    pub(crate) highlighters: Vec<Arc<Mutex<Highlighter>>>,
    /// The code blocks with text drawn plain, awaiting its colour.
    pub(crate) plain: Vec<(Arc<Mutex<Highlighter>>, SharedString)>,
}

#[derive(Default)]
struct Laid {
    mt: f32,
    mb: f32,
    height: f32,
    items: Vec<Item>,
}

struct Ctx<'a> {
    shaper: &'a Shaper<'a>,
    zoom: f32,
    note: bool,
    message: bool,
    text: String,
    codes: Vec<SharedString>,
    ink: Ink,
    ul_depth: usize,
    scrolls: usize,
    previous: Option<&'a BlockLayout>,
    defer: Defer,
    highlighters: Vec<Arc<Mutex<Highlighter>>>,
    plain: Vec<(Arc<Mutex<Highlighter>>, SharedString)>,
}

/// Puts children under one another with collapsed margins between them.
fn stack(children: Vec<Laid>) -> Laid {
    let mut out = Laid::default();
    for (i, child) in children.into_iter().enumerate() {
        let y = if i == 0 {
            out.mt = child.mt;
            0.0
        } else {
            out.height + out.mb.max(child.mt)
        };
        out.items.extend(child.items.into_iter().map(|mut item| {
            item.shift(0.0, y);
            item
        }));
        out.height = y + child.height;
        out.mb = child.mb;
    }
    out
}

fn separate(text: &mut String, with: &str) {
    if !text.is_empty() {
        let have = text.len() - text.trim_end_matches('\n').len();
        for _ in have..with.len() {
            text.push('\n');
        }
    }
}

impl Ctx<'_> {
    fn z(&self, v: f32) -> f32 {
        v * self.zoom
    }

    fn base(&self) -> Face {
        if self.message {
            Face::sans(self.z(14.0), 1.5)
        } else if self.note {
            Face::sans(self.z(13.0), 1.625)
        } else {
            Face::sans(self.z(15.0), 1.62)
        }
    }

    /// The face of inline code inside text set in `around`.
    fn code_face(&self, around: &Face) -> Face {
        Face {
            strong: around.strong,
            italic: around.italic,
            ..Face::mono(self.z(13.0), around.line_height / around.size)
        }
    }

    fn scroll_id(&mut self) -> usize {
        self.scrolls += 1;
        self.scrolls - 1
    }

    fn span(&self, text: &str, style: &Style, face: Face, ink: Ink) -> Span {
        let mut face = face;
        let mut ink = ink;
        if style.strike {
            ink = Ink::Text2;
        }
        if style.strong {
            face.strong = true;
        }
        if style.emphasis {
            face.italic = true;
        }
        if style.link.is_some() {
            ink = Ink::Mode;
        }
        if style.code {
            face = self.code_face(&face);
        }
        Span {
            text: text.to_string(),
            face,
            ink,
            underline: style.link.is_some(),
            strike: style.strike,
            pre: false,
            pill: style.code.then_some(Ink::Surface2),
            action: style
                .link
                .as_ref()
                .map(|l| Action::Link(SharedString::from(l.url.clone()))),
        }
    }

    fn math_strut(&self, m: &MathLayout, em: f32) -> (f32, f32) {
        // The formula's own line box, set in its main face at line height 1.2.
        let system = self.shaper.system;
        let id = system.resolve_font(&gpui::font("KaTeX_Main"));
        let ascent = f32::from(system.ascent(id, px(em))).round();
        let descent = f32::from(system.descent(id, px(em))).abs().round();
        let lh = unit(em * 1.2);
        let half = ((lh - ascent - descent) / 2.0).floor();
        (
            (ascent + half).max(m.height * em),
            (lh - ascent - half).max(m.depth * em),
        )
    }

    fn math_atom(&self, f: &Formula, face: &Face, ink: Ink) -> Option<Atom> {
        let m = math(&f.tex, f.display)?;
        let em = face.size * 1.06;
        let (ascent, descent) = self.math_strut(&m, em);
        Some(Atom {
            width: m.width * em,
            ascent,
            descent,
            items: vec![Item::Math {
                x: 0.0,
                baseline: 0.0,
                em,
                math: m,
                ink,
                top: 0.0,
                height: 0.0,
                range: 0..0,
            }],
            text: f.raw.clone(),
        })
    }

    fn label(&self, text: &str, face: Face, x: f32, baseline: f32, ink: Ink) -> (Run, f32) {
        // A file's name may hold a line break, and a label has one line.
        let text = &text.replace(['\n', '\r'], " ");
        let line = self.shaper.shape(text, &face);
        let width = f32::from(line.width);
        let run = Run {
            x,
            baseline,
            width,
            top: 0.0,
            height: 0.0,
            line,
            text: SharedString::from(text.to_string()),
            ink,
            underline: false,
            strike: false,
            strong: face.strong,
            italic: face.italic,
            code: face.family == Family::Mono,
            link: None,
            recorded: Some(0.0),
            range: 0..0,
        };
        (run, width)
    }

    /// A named file: its glyph and name, in a tinted chip when named as code.
    fn file_atom(
        &self,
        file: &FileRef,
        label: &str,
        code: bool,
        style: &Style,
        face: &Face,
    ) -> Atom {
        let extension = file
            .path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let icon = match extension.as_str() {
            "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "ico" | "bmp" => {
                Icon::FileImage
            }
            "md" | "markdown" | "mdx" | "txt" | "rst" | "log" | "csv" | "tsv" | "adoc" => {
                Icon::FileText
            }
            "" => Icon::File,
            _ => Icon::FileCode,
        };
        let mut face = *face;
        if code {
            face = self.code_face(&face);
        }
        face.strong |= style.strong;
        face.italic |= style.emphasis;
        let (ascent, descent) = self.shaper.strut(&face);
        let size = face.size;
        let (pad, gap) = if code {
            (self.z(6.0), self.z(5.0))
        } else {
            (0.0, self.z(4.0))
        };
        let (run, text_width) = self.label(label, face, pad + size + gap, 0.0, Ink::Mode);
        let width = pad + size + gap + text_width + pad;
        let mut items = Vec::new();
        let (up, down, icon_y, baseline) = if code {
            // The glyph's foot is the chip's baseline; the name sits above it.
            let height = ascent + descent + self.z(2.0);
            let up = height / 2.0 + size / 2.0;
            (up, height - up, -size, self.z(1.0) + ascent - up)
        } else {
            let height = ascent + descent;
            (ascent, descent, -ascent + (height - size) / 2.0, 0.0)
        };
        if code {
            items.push(Item::Quad {
                rect: Rect::new(0.0, -up, width, up + down),
                fill: Some(Ink::ModeBg),
                radius: self.z(5.0),
                border: None,
            });
        }
        items.push(Item::Icon {
            rect: Rect::new(pad, icon_y, size, size),
            icon,
            ink: Ink::Mode,
        });
        items.push(Item::Run(Box::new(Run { baseline, ..run })));
        items.push(Item::Hit {
            rect: Rect::new(0.0, -up, width, up + down),
            action: Action::File {
                path: file.path.clone().into(),
                line: file.line,
            },
        });
        Atom {
            width,
            ascent: up,
            descent: down,
            items,
            text: label.to_string(),
        }
    }

    fn inlines(&self, list: &[Inline], face: Face, ink: Ink, width: f32) -> Vec<Inl> {
        let mut out = Vec::with_capacity(list.len());
        for inline in list {
            match inline {
                Inline::Text(t, style) => out.push(Inl::Text(self.span(t, style, face, ink))),
                Inline::Break => out.push(Inl::Break),
                Inline::File {
                    file,
                    label,
                    code,
                    style,
                } => {
                    out.push(Inl::Atom(self.file_atom(file, label, *code, style, &face)));
                }
                Inline::Math(f, style) => match self.math_atom(f, &face, ink) {
                    Some(mut atom) if f.display => {
                        // A display formula takes a line of its own, centred.
                        let dx = ((width - atom.width) / 2.0).max(0.0);
                        atom.items.iter_mut().for_each(|i| i.shift(dx, 0.0));
                        atom.width = atom.width.max(width);
                        out.push(Inl::Break);
                        out.push(Inl::Atom(atom));
                        out.push(Inl::Break);
                    }
                    Some(atom) => out.push(Inl::Atom(atom)),
                    None => {
                        let mut span = self.span(&f.raw, style, face, ink);
                        span.face = self.code_face(&face);
                        span.ink = Ink::Crit;
                        out.push(Inl::Text(span));
                    }
                },
            }
        }
        out
    }

    fn flow(&mut self, inls: &[Inl], face: &Face, width: f32) -> Flow {
        flow(self.shaper, inls, face, width, &mut self.text)
    }

    fn paragraph(
        &mut self,
        list: &[Inline],
        face: Face,
        ink: Ink,
        width: f32,
        margins: (f32, f32),
        prefix: Option<Atom>,
    ) -> Laid {
        let mut inls = Vec::new();
        if let Some(atom) = prefix {
            inls.push(Inl::Atom(atom));
            inls.push(Inl::Text(self.span(" ", &Style::default(), face, ink)));
        }
        inls.extend(self.inlines(list, face, ink, width));
        let out = self.flow(&inls, &face, width);
        Laid {
            mt: margins.0,
            mb: margins.1,
            height: out.height,
            items: out.items,
        }
    }

    fn blocks(&mut self, list: &[Block], width: f32) -> Vec<Laid> {
        list.iter()
            .map(|b| {
                separate(&mut self.text, "\n\n");
                self.block(b, width)
            })
            .collect()
    }

    fn block(&mut self, block: &Block, width: f32) -> Laid {
        let ink = self.ink;
        match block {
            Block::Paragraph(list) => {
                let face = self.base();
                self.paragraph(list, face, ink, width, (0.0, self.z(10.0)), None)
            }
            Block::Heading(level, list) => {
                let size = match (self.note, level) {
                    (true, _) => 13.0,
                    (false, 1) => 19.0,
                    (false, 2) => 17.0,
                    (false, _) => 15.0,
                };
                let mut face = Face::sans(self.z(size), 1.35);
                face.strong = true;
                let ink = if self.note || *level >= 4 {
                    Ink::Text2
                } else {
                    ink
                };
                let margins = if self.note { (8.0, 2.0) } else { (18.0, 6.0) };
                self.paragraph(
                    list,
                    face,
                    ink,
                    width,
                    (self.z(margins.0), self.z(margins.1)),
                    None,
                )
            }
            Block::Plain(list) => {
                let face = self.base();
                let mut inls = self.inlines(list, face, ink, width);
                for inl in &mut inls {
                    if let Inl::Text(span) = inl {
                        span.pre = true;
                    }
                }
                let out = self.flow(&inls, &face, width);
                Laid {
                    height: out.height,
                    items: out.items,
                    ..Laid::default()
                }
            }
            Block::Raw(text) => {
                let face = self.base();
                let inls = [Inl::Text(self.span(text, &Style::default(), face, ink))];
                let out = self.flow(&inls, &face, width);
                Laid {
                    height: out.height,
                    items: out.items,
                    ..Laid::default()
                }
            }
            Block::Rule => Laid {
                mt: self.z(18.0),
                mb: self.z(18.0),
                height: self.z(1.0),
                items: vec![Item::Quad {
                    rect: Rect::new(0.0, 0.0, width, self.z(1.0)),
                    fill: Some(Ink::Hair),
                    radius: 0.0,
                    border: None,
                }],
            },
            Block::Code { lang, text } => self.code(lang, text, width),
            Block::Math(f) => self.display_math(f, width),
            Block::Quote(children) => {
                let indent = self.z(16.0);
                let pad = self.z(1.0);
                self.ink = Ink::Text2;
                let children = self.blocks(children, (width - indent).max(0.0));
                self.ink = ink;
                let inner = stack(children);
                let height = pad + inner.mt + inner.height + inner.mb + pad;
                let mut items = vec![Item::Quad {
                    rect: Rect::new(0.0, 0.0, self.z(2.0), height),
                    fill: Some(Ink::Border),
                    radius: 0.0,
                    border: None,
                }];
                items.extend(inner.items.into_iter().map(|mut item| {
                    item.shift(indent, pad + inner.mt);
                    item
                }));
                Laid {
                    mt: 0.0,
                    mb: self.z(10.0),
                    height,
                    items,
                }
            }
            Block::List(list) => self.list(list, width, false),
            Block::Table(table) => self.table(table, width),
        }
    }

    fn list(&mut self, list: &List, width: f32, nested: bool) -> Laid {
        let indent = self.z(22.0);
        let face = self.base();
        let ink = self.ink;
        let depth = self.ul_depth;
        if list.start.is_none() {
            self.ul_depth += 1;
        }
        let mut items = Vec::with_capacity(list.items.len());
        for (n, item) in list.items.iter().enumerate() {
            separate(&mut self.text, "\n");
            // A tight task item hangs back into the padding and has no marker.
            // A loose one holds its box inside the paragraph.
            let hangs = item.task.is_some() && list.tight;
            let x = if hangs { indent - self.z(18.0) } else { indent };
            let inner_width = (width - x).max(0.0);
            let mut checkbox = item.task.map(|ticked| self.checkbox(ticked));
            let mut children = Vec::new();
            for block in &item.blocks {
                if !children.is_empty() {
                    separate(&mut self.text, "\n");
                }
                children.push(match block {
                    Block::Paragraph(inline) => {
                        let margins = (0.0, if list.tight { 0.0 } else { self.z(4.0) });
                        self.paragraph(inline, face, ink, inner_width, margins, checkbox.take())
                    }
                    Block::List(inner) => {
                        let mut laid = self.list(inner, inner_width, true);
                        laid.mt = laid.mt.max(self.z(4.0));
                        laid
                    }
                    other => self.block(other, inner_width),
                });
            }
            if checkbox.is_some() || children.is_empty() {
                let line = self.paragraph(&[], face, ink, inner_width, (0.0, 0.0), checkbox.take());
                children.insert(0, line);
            }
            let mut laid = stack(children);
            laid.mb = laid.mb.max(self.z(4.0));
            for i in &mut laid.items {
                i.shift(x, 0.0);
            }
            if !hangs {
                self.marker(
                    list.start.map(|s| s.saturating_add(n as u64)),
                    depth,
                    x,
                    &face,
                    ink,
                    &mut laid.items,
                );
            }
            items.push(laid);
        }
        self.ul_depth = depth;
        let mut out = stack(items);
        let own = if nested { 0.0 } else { self.z(10.0) };
        out.mb = out.mb.max(own);
        out
    }

    fn marker(
        &self,
        number: Option<u64>,
        depth: usize,
        x: f32,
        face: &Face,
        ink: Ink,
        items: &mut Vec<Item>,
    ) {
        let (ascent, _) = self.shaper.strut(face);
        match number {
            Some(n) => {
                let tabular = Face {
                    tabular: true,
                    ..*face
                };
                let (mut run, width) = self.label(&format!("{n}. "), tabular, 0.0, ascent, ink);
                run.x = x - width;
                run.recorded = None;
                items.push(Item::Run(Box::new(run)));
            }
            None => {
                let system = self.shaper.system;
                let id = system.resolve_font(&face.font(&self.shaper.mono));
                let font_ascent = f32::from(system.ascent(id, px(face.size))).round() as i32;
                let third = font_ascent * 2 / 3;
                let size = ((third + 1) / 2) as f32;
                let y = ascent - font_ascent as f32 + (3 * (font_ascent - third) / 2) as f32;
                let rect = Rect::new(x - self.z(16.0), y, size, size);
                items.push(match depth {
                    0 => Item::Quad {
                        rect,
                        fill: Some(ink),
                        radius: size / 2.0,
                        border: None,
                    },
                    1 => Item::Quad {
                        rect,
                        fill: None,
                        radius: size / 2.0,
                        border: Some(ink),
                    },
                    _ => Item::Quad {
                        rect,
                        fill: Some(ink),
                        radius: 0.0,
                        border: None,
                    },
                });
            }
        }
    }

    fn checkbox(&self, ticked: bool) -> Atom {
        let size = self.z(13.0);
        let left = 0.0;
        let rect = Rect::new(left, -size, size, size);
        let mut items = vec![Item::Quad {
            rect,
            fill: ticked.then_some(Ink::Ticked),
            radius: self.z(2.5),
            border: Some(Ink::Disabled),
        }];
        if ticked {
            items.push(Item::Icon {
                rect: Rect::new(
                    left + self.z(1.5),
                    -size + self.z(1.5),
                    self.z(10.0),
                    self.z(10.0),
                ),
                icon: Icon::Check,
                ink: Ink::Surface2,
            });
        }
        Atom {
            width: left + size + self.z(6.0),
            ascent: size + self.z(3.0),
            descent: 0.0,
            items,
            text: String::new(),
        }
    }

    fn display_math(&mut self, f: &Formula, width: f32) -> Laid {
        let face = self.base();
        let margin = self.z(12.0);
        let pad = self.z(2.0);
        let Some(mut atom) = self.math_atom(f, &face, self.ink) else {
            let mut span = self.span(&f.raw, &Style::default(), face, Ink::Crit);
            span.face = self.code_face(&face);
            let out = self.flow(&[Inl::Text(span)], &face, width);
            return Laid {
                mt: 0.0,
                mb: margin,
                height: out.height,
                items: out.items,
            };
        };
        let height = pad + atom.ascent + atom.descent + pad;
        let range = self.text.len()..self.text.len() + f.raw.len();
        self.text.push_str(&f.raw);
        let x = ((width - atom.width) / 2.0).max(0.0);
        for item in &mut atom.items {
            item.shift(x, pad + atom.ascent);
            if let Item::Math {
                top,
                height: h,
                range: r,
                ..
            } = item
            {
                (*top, *h, *r) = (0.0, height, range.clone());
            }
        }
        let items = if atom.width > width + 0.5 {
            vec![Item::Scroll {
                id: self.scroll_id(),
                view: Rect::new(0.0, 0.0, width, height),
                width: atom.width,
                items: atom.items,
            }]
        } else {
            atom.items
        };
        Laid {
            mt: 0.0,
            mb: margin,
            height,
            items,
        }
    }

    fn code(&mut self, lang: &str, code: &str, width: f32) -> Laid {
        let border = self.z(1.0);
        let inner = (width - 2.0 * border).max(0.0);
        let face = Face::mono(self.z(12.5), 1.55);
        let (ascent, _) = self.shaper.strut(&face);
        let line_height = unit(face.line_height);
        let mut items = Vec::new();
        let mut y = border;
        if !lang.is_empty() {
            let mut label = Face::mono(self.z(11.0), 1.62);
            label.spacing = self.z(0.44);
            let (up, down) = self.shaper.strut(&label);
            let (run, _) = self.label(
                lang,
                label,
                border + self.z(13.0),
                y + self.z(7.0) + up,
                Ink::Muted,
            );
            items.push(Item::Run(Box::new(run)));
            y += self.z(7.0) + up + down;
        }
        let pad_x = self.z(13.0);
        let pad_y = self.z(11.0);

        let nth = self.highlighters.len();
        let previous = self.previous.and_then(|p| p.highlighters.get(nth).cloned());
        let highlighter = previous.unwrap_or_else(|| Arc::new(Mutex::new(Highlighter::new(lang))));
        let mut waits = false;
        let spans: Spans = highlighter
            .lock()
            .map(|mut h| {
                if self.defer == Defer::New {
                    let (spans, all) = h.known(code);
                    waits = !all;
                    return spans;
                }
                waits = self.defer == Defer::Unready && !h.ready(code);
                if waits {
                    Spans::new()
                } else {
                    h.update(code).clone()
                }
            })
            .unwrap_or_default();
        if waits {
            self.plain
                .push((highlighter.clone(), code.to_string().into()));
        }
        self.highlighters.push(highlighter);

        let base = self.text.len();
        self.text.push_str(code);
        let advance = f32::from(self.shaper.shape(" ", &face).width);
        let mut body = Vec::new();
        let mut widest: f32 = 0.0;
        let mut at = 0;
        let mut next = 0;
        let mut top = y + pad_y;
        let count = if code.is_empty() {
            0
        } else {
            code.split('\n').count()
        };
        for line in code.split('\n').take(count) {
            let end = at + line.len();
            let mut x = 0.0;
            let mut column = 0usize;
            // Cut the line where a token starts or ends, and at each tab.
            let mut cuts: Vec<(Range<usize>, Option<Token>)> = Vec::new();
            let mut from = at;
            while next < spans.len() && spans[next].0.start < end {
                let (range, token) = &spans[next];
                let (a, b) = (range.start.max(from), range.end.min(end));
                if a > from {
                    cuts.push((from..a, None));
                }
                if b > a {
                    cuts.push((a..b, Some(*token)));
                    from = b;
                }
                if range.end > end {
                    break;
                }
                next += 1;
            }
            if end > from {
                cuts.push((from..end, None));
            }
            for (range, token) in cuts {
                let Some(piece) = code.get(range.clone()) else {
                    continue;
                };
                // The tabs that lead a part of this cut, for its record.
                let mut tabbed = 0.0;
                let mut offset = range.start;
                for (n, part) in piece.split('\t').enumerate() {
                    if n > 0 {
                        let step = 4 - column % 4;
                        x += advance * step as f32;
                        tabbed += advance * step as f32;
                        column += step;
                        offset += 1;
                    }
                    if part.is_empty() {
                        continue;
                    }
                    let mut face = face;
                    face.italic = token == Some(Token::Comment);
                    let ink = token.map_or(Ink::Text2, Ink::Code);
                    let (mut run, w) = self.label(part, face, x, top + ascent, ink);
                    run.top = top;
                    run.height = line_height;
                    run.range = base + offset..base + offset + part.len();
                    run.recorded = Some(std::mem::take(&mut tabbed));
                    body.push(Item::Run(Box::new(run)));
                    x += w;
                    column += part.chars().count();
                    offset += part.len();
                }
            }
            widest = widest.max(x);
            top += line_height;
            at = end + 1;
        }
        let body_height = pad_y + line_height * count as f32 + pad_y;
        for item in &mut body {
            item.shift(border + pad_x, 0.0);
        }
        let content = widest + 2.0 * pad_x;
        if content > inner + 0.5 {
            items.push(Item::Scroll {
                id: self.scroll_id(),
                view: Rect::new(border, y, inner, body_height),
                width: content,
                items: body,
            });
        } else {
            items.extend(body);
        }
        let height = y + body_height + border;
        let mut all = vec![Item::Quad {
            rect: Rect::new(0.0, 0.0, width, height),
            fill: Some(Ink::Surface2),
            radius: self.z(12.0),
            border: Some(Ink::Hair),
        }];
        all.append(&mut items);
        all.push(Item::Copy {
            rect: Rect::new(
                width - border - self.z(32.0),
                border + self.z(4.0),
                self.z(26.0),
                self.z(26.0),
            ),
            code: self.codes.len(),
        });
        self.codes.push(SharedString::from(code.to_string()));
        Laid {
            mt: 0.0,
            mb: self.z(12.0),
            height,
            items: all,
        }
    }

    fn table(&mut self, table: &Table, width: f32) -> Laid {
        let border = self.z(1.0);
        let (pad_x, pad_y) = (self.z(10.0), self.z(6.0));
        let face = if self.note {
            Face::sans(self.z(14.0), 1.625)
        } else {
            Face::sans(self.z(14.0), 1.62)
        };
        let head_face = Face {
            strong: true,
            ..face
        };
        let ink = self.ink;
        let columns = table.head.len();
        let rows: Vec<&Vec<Vec<Inline>>> =
            std::iter::once(&table.head).chain(&table.rows).collect();

        let mut min = vec![0.0f32; columns];
        let mut max = vec![0.0f32; columns];
        let cells: Vec<Vec<Vec<Inl>>> = rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                (0..columns)
                    .map(|c| {
                        let list = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
                        let (face, ink) = if r == 0 {
                            (head_face, Ink::Text)
                        } else {
                            (face, ink)
                        };
                        let inls = self.inlines(list, face, ink, 0.0);
                        let (mut low, high) = intrinsic(self.shaper, &inls);
                        if r == 0 {
                            low = high;
                        }
                        min[c] = min[c].max(low);
                        max[c] = max[c].max(high);
                        inls
                    })
                    .collect()
            })
            .collect();

        let chrome = columns as f32 * 2.0 * pad_x + (columns + 1) as f32 * border;
        let low: f32 = min.iter().sum();
        let high: f32 = max.iter().sum();
        let room = (width - chrome).max(0.0);
        let widths: Vec<f32> = if high <= room {
            max
        } else if low >= room {
            min
        } else {
            let share = (room - low) / (high - low);
            min.iter()
                .zip(&max)
                .map(|(a, b)| a + (b - a) * share)
                .collect()
        };
        let total: f32 = widths.iter().sum::<f32>() + chrome;

        let mut items = Vec::new();
        let mut y = 0.0;
        let line = |rect: Rect| Item::Quad {
            rect,
            fill: Some(Ink::Hair),
            radius: 0.0,
            border: None,
        };
        for (r, row) in cells.iter().enumerate() {
            separate(&mut self.text, "\n");
            let mut x = border;
            let mut tallest: f32 = 0.0;
            let mut content = Vec::new();
            for (c, inls) in row.iter().enumerate() {
                if c > 0 {
                    self.text.push('\t');
                }
                let face = if r == 0 { head_face } else { face };
                // The slack keeps a column sized to its widest line on one line.
                let out = self.flow(inls, &face, widths[c] + 0.05);
                tallest = tallest.max(out.height);
                content.extend(out.items.into_iter().map(|mut item| {
                    item.shift(x + pad_x, y + border + pad_y);
                    item
                }));
                x += widths[c] + 2.0 * pad_x + border;
            }
            let height = tallest + 2.0 * pad_y + border;
            if r == 0 {
                items.push(Item::Quad {
                    rect: Rect::new(0.0, y, total, height + border),
                    fill: Some(Ink::Surface2),
                    radius: 0.0,
                    border: None,
                });
            }
            items.push(line(Rect::new(0.0, y, total, border)));
            items.append(&mut content);
            y += height;
        }
        items.push(line(Rect::new(0.0, y, total, border)));
        let height = y + border;
        let mut x = 0.0;
        for w in std::iter::once(None).chain(widths.iter().map(Some)) {
            if let Some(w) = w {
                x += w + 2.0 * pad_x + border;
            }
            items.push(line(Rect::new(x, 0.0, border, height)));
        }
        let items = if total > width + 0.5 {
            vec![Item::Scroll {
                id: self.scroll_id(),
                view: Rect::new(0.0, 0.0, width, height),
                width: total,
                items,
            }]
        } else {
            items
        };
        Laid {
            mt: 0.0,
            mb: self.z(12.0),
            height,
            items,
        }
    }
}

/// Lays out one top-level block. `previous` is what stood in its place before,
/// whose parse state a growing code block carries on from. What `defer` leaves
/// uncoloured is listed in `plain`.
pub(crate) fn layout_block(
    shaper: &Shaper,
    block: &Block,
    params: &Params,
    previous: Option<&BlockLayout>,
    defer: Defer,
) -> BlockLayout {
    let mut ctx = Ctx {
        shaper,
        zoom: params.zoom,
        note: params.variant == Variant::Note,
        message: params.variant == Variant::Message,
        text: String::new(),
        codes: Vec::new(),
        ink: if params.variant == Variant::Note {
            Ink::Text2
        } else {
            Ink::Text
        },
        ul_depth: 0,
        scrolls: 0,
        previous,
        defer,
        highlighters: Vec::new(),
        plain: Vec::new(),
    };
    let laid = ctx.block(block, params.width);
    BlockLayout {
        margin_top: laid.mt,
        margin_bottom: laid.mb,
        height: laid.height,
        items: laid.items,
        text: ctx.text,
        codes: ctx.codes,
        highlighters: ctx.highlighters,
        plain: ctx.plain,
    }
}
