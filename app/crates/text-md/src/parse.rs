//! Markdown to blocks, by way of comrak with chat line breaks.

use crate::extract::{SLOT_CLOSE, SLOT_OPEN, extract};
use crate::links::{file_target, has_scheme, safe_url};
use crate::{Align, Block, Formula, Inline, Item, Link, List, Options, Style, Table};
use comrak::nodes::{AstNode, ListType, NodeValue, TableAlignment};
use std::sync::Arc;

/// Containers nested deeper than this are drawn as their text.
const MAX_DEPTH: usize = 24;
/// A table header wider than this is left as text.
const MAX_COLUMNS: usize = 128;

fn is_delimiter_row(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.contains('|') && line.bytes().all(|b| b"|-: \t".contains(&b))
}

/// Ends the block above a table that starts at the margin, so a list or quote
/// does not take it as a lazy continuation, and reports whether tables are
/// narrow enough to parse.
fn prepare(source: &str) -> (String, bool) {
    let mut out = String::with_capacity(source.len());
    let mut lines = source.split_inclusive('\n').peekable();
    let mut fence: Option<(u8, usize)> = None;
    let mut previous = "";
    let mut tables = true;
    while let Some(line) = lines.next() {
        let body = line.trim_start_matches(' ');
        let first = body.bytes().next().unwrap_or(0);
        let size = body.bytes().take_while(|&b| b == first).count();
        match fence {
            Some((c, n)) => {
                if first == c && size >= n && body[size..].trim().is_empty() {
                    fence = None;
                }
            }
            None => {
                if (first == b'`' || first == b'~') && size >= 3 {
                    fence = Some((first, size));
                } else if is_delimiter_row(line) {
                    tables &= line.matches('|').count() <= MAX_COLUMNS + 1;
                } else if line.starts_with('|')
                    && !previous.trim().is_empty()
                    && !previous.trim_start().starts_with('|')
                    && lines.peek().is_some_and(|next| is_delimiter_row(next))
                {
                    out.push('\n');
                }
            }
        }
        out.push_str(line);
        previous = line;
    }
    (out, tables)
}

struct Walk<'f> {
    formulas: &'f [Formula],
    options: Options,
}

impl Walk<'_> {
    /// Splits text at formula slots, handing each piece to `text` or `math`.
    fn split<T>(
        &self,
        s: &str,
        out: &mut T,
        text: impl Fn(&mut T, &str),
        math: impl Fn(&mut T, &Formula),
    ) {
        let mut rest = s;
        while let Some(at) = rest.find(SLOT_OPEN) {
            text(out, &rest[..at]);
            rest = &rest[at + SLOT_OPEN.len_utf8()..];
            let Some(end) = rest.find(SLOT_CLOSE) else {
                break;
            };
            if let Some(f) = rest[..end]
                .parse()
                .ok()
                .and_then(|i: usize| self.formulas.get(i))
            {
                math(out, f);
            }
            rest = &rest[end + SLOT_CLOSE.len_utf8()..];
        }
        text(out, rest);
    }

    /// Puts the formulas back as they were written, for code and addresses.
    fn restore(&self, s: &str) -> String {
        let mut out = String::new();
        self.split(s, &mut out, |o, t| o.push_str(t), |o, f| o.push_str(&f.raw));
        out
    }

    fn push_text(&self, out: &mut Vec<Inline>, s: &str, style: &Style) {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(Inline::Text(t, st)) if st == style => t.push_str(s),
            _ => out.push(Inline::Text(s.to_string(), style.clone())),
        }
    }

    fn push_mixed(&self, out: &mut Vec<Inline>, s: &str, style: &Style) {
        self.split(
            s,
            out,
            |o, t| self.push_text(o, t, style),
            |o, f| o.push(Inline::Math(f.clone(), style.clone())),
        );
    }

    fn plain<'a>(&self, node: &'a AstNode<'a>) -> String {
        let mut out = String::new();
        for n in node.descendants() {
            match &n.data.borrow().value {
                NodeValue::Text(t) => out.push_str(t),
                NodeValue::Code(c) => out.push_str(&c.literal),
                NodeValue::HtmlInline(h) => out.push_str(h),
                NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
                _ => {}
            }
        }
        self.restore(&out)
    }

    fn inlines<'a>(
        &self,
        node: &'a AstNode<'a>,
        style: &Style,
        depth: usize,
        out: &mut Vec<Inline>,
    ) {
        for child in node.children() {
            let data = child.data.borrow();
            let mut nested = style.clone();
            match &data.value {
                NodeValue::Text(t) => self.push_mixed(out, t, style),
                NodeValue::SoftBreak | NodeValue::LineBreak => out.push(Inline::Break),
                NodeValue::Code(c) => {
                    let text = self.restore(&c.literal);
                    match file_target(&text).filter(|_| self.options.files) {
                        Some(file) => out.push(Inline::File {
                            file,
                            label: basename(&text),
                            code: true,
                            style: style.clone(),
                        }),
                        None => {
                            nested.code = true;
                            self.push_text(out, &text, &nested);
                        }
                    }
                }
                NodeValue::HtmlInline(h) => self.push_mixed(out, h, style),
                NodeValue::Emph(_) | NodeValue::Strong(_) | NodeValue::Strikethrough(_)
                    if depth < MAX_DEPTH =>
                {
                    match &data.value {
                        NodeValue::Emph(_) => nested.emphasis = true,
                        NodeValue::Strong(_) => nested.strong = true,
                        _ => nested.strike = true,
                    }
                    self.inlines(child, &nested, depth + 1, out);
                }
                NodeValue::Link(link) => {
                    let href = self.restore(&link.url);
                    let file = if has_scheme(&href) && !href.starts_with("file://") {
                        None
                    } else {
                        file_target(&href)
                    };
                    match file {
                        Some(file) if self.options.files => out.push(Inline::File {
                            file,
                            label: self.plain(child),
                            code: false,
                            style: style.clone(),
                        }),
                        file => {
                            if file.is_none() {
                                nested.link = safe_url(&href).map(|url| {
                                    Arc::new(Link {
                                        url,
                                        title: self.restore(&link.title),
                                    })
                                });
                            }
                            if depth < MAX_DEPTH {
                                self.inlines(child, &nested, depth + 1, out);
                            } else {
                                self.push_text(out, &self.plain(child), &nested);
                            }
                        }
                    }
                }
                NodeValue::Image(link) => {
                    let href = self.restore(&link.url);
                    let mut label = self.plain(child);
                    if label.is_empty() {
                        label = if href.is_empty() {
                            "image".into()
                        } else {
                            href.clone()
                        };
                    }
                    if let Some(url) = safe_url(&href) {
                        nested.link = Some(Arc::new(Link {
                            url,
                            title: self.restore(&link.title),
                        }));
                    }
                    self.push_text(out, &label, &nested);
                }
                _ => {
                    let text = self.plain(child);
                    self.push_text(out, &text, style);
                }
            }
        }
    }

    fn content<'a>(&self, node: &'a AstNode<'a>) -> Vec<Inline> {
        let mut out = Vec::new();
        self.inlines(node, &Style::default(), 0, &mut out);
        out
    }

    fn blocks<'a>(&self, node: &'a AstNode<'a>, depth: usize) -> Vec<Block> {
        let mut out = Vec::new();
        for child in node.children() {
            self.block(child, depth, &mut out);
        }
        out
    }

    fn block<'a>(&self, node: &'a AstNode<'a>, depth: usize, out: &mut Vec<Block>) {
        let data = node.data.borrow();
        match &data.value {
            NodeValue::Paragraph => {
                let inlines = self.content(node);
                match inlines.as_slice() {
                    [Inline::Math(f, _)] if f.display => out.push(Block::Math(f.clone())),
                    _ => out.push(Block::Paragraph(inlines)),
                }
            }
            NodeValue::Heading(h) => out.push(Block::Heading(h.level, self.content(node))),
            NodeValue::ThematicBreak(_) => out.push(Block::Rule),
            NodeValue::CodeBlock(c) => {
                let word = c.info.split_whitespace().next().unwrap_or("");
                let shown = word.len() <= 20
                    && word
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+#._-".contains(c));
                out.push(Block::Code {
                    lang: if shown {
                        word.to_string()
                    } else {
                        String::new()
                    },
                    text: self.restore(c.literal.trim_end_matches('\n')),
                });
            }
            NodeValue::HtmlBlock(h) => {
                let mut inlines = Vec::new();
                self.push_mixed(&mut inlines, h.literal.trim_end(), &Style::default());
                let text = inlines
                    .iter()
                    .map(|i| match i {
                        Inline::Text(t, _) => t.clone(),
                        Inline::Math(f, _) => f.raw.clone(),
                        _ => String::new(),
                    })
                    .collect();
                out.push(Block::Raw(text));
            }
            NodeValue::BlockQuote if depth < MAX_DEPTH => {
                out.push(Block::Quote(self.blocks(node, depth + 1)));
            }
            NodeValue::List(list) if depth < MAX_DEPTH => {
                let items = node
                    .children()
                    .map(|item| {
                        let task = match &item.data.borrow().value {
                            NodeValue::TaskItem(t) => Some(t.symbol.is_some()),
                            _ => None,
                        };
                        Item {
                            task,
                            blocks: self.blocks(item, depth + 1),
                        }
                    })
                    .collect();
                out.push(Block::List(List {
                    start: (list.list_type == ListType::Ordered).then_some(list.start as u64),
                    tight: list.tight,
                    items,
                }));
            }
            NodeValue::Table(table) => {
                let align = table
                    .alignments
                    .iter()
                    .map(|a| match a {
                        TableAlignment::Center => Align::Center,
                        TableAlignment::Right => Align::Right,
                        _ => Align::Left,
                    })
                    .collect();
                let mut rows = node.children().map(|row| {
                    row.children()
                        .map(|cell| self.content(cell))
                        .collect::<Vec<_>>()
                });
                let head = rows.next().unwrap_or_default();
                out.push(Block::Table(Table {
                    align,
                    head,
                    rows: rows.collect(),
                }));
            }
            _ => {
                // A container too deep to draw, or a node no option produces.
                let text = self.plain(node);
                if !text.is_empty() {
                    out.push(Block::Paragraph(vec![Inline::Text(text, Style::default())]));
                }
            }
        }
    }
}

pub(crate) fn basename(label: &str) -> String {
    let path = match crate::links::file_target(label) {
        Some(f) if f.line > 0 => f.path,
        _ => label.to_string(),
    };
    path.rsplit('/').next().unwrap_or(label).to_string()
}

pub fn parse(source: &str, options: Options) -> Vec<Block> {
    let (text, formulas) = extract(source);
    let (text, tables) = prepare(&text);
    let mut o = comrak::Options::default();
    o.extension.strikethrough = true;
    o.extension.table = tables;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, &text, &o);
    Walk {
        formulas: &formulas,
        options,
    }
    .blocks(root, 0)
}
