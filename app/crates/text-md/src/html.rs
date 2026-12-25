//! Blocks as HTML with no scripts, styles or remote content, for copying.
//! Every string from the source is escaped.

use crate::{Align, Block, Inline, List, Style, Table};

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn wrap(style: &Style, mut inner: String) -> String {
    for (on, tag) in [
        (style.code, "code"),
        (style.strike, "del"),
        (style.emphasis, "em"),
        (style.strong, "strong"),
    ] {
        if on {
            inner = format!("<{tag}>{inner}</{tag}>");
        }
    }
    if let Some(link) = &style.link {
        inner = format!("<a href=\"{}\">{inner}</a>", escape_html(&link.url));
    }
    inner
}

pub(crate) fn inlines(items: &[Inline]) -> String {
    items
        .iter()
        .map(|i| match i {
            Inline::Text(t, s) => wrap(s, escape_html(t)),
            Inline::Break => "<br>".into(),
            Inline::Math(f, s) => wrap(s, escape_html(&f.raw)),
            Inline::File {
                label, code, style, ..
            } => wrap(
                &Style {
                    code: *code,
                    ..style.clone()
                },
                escape_html(label),
            ),
        })
        .collect()
}

fn list(l: &List) -> String {
    let tag = if l.start.is_some() { "ol" } else { "ul" };
    let start = match l.start {
        Some(n) if n != 1 => format!(" start=\"{n}\""),
        _ => String::new(),
    };
    let items: String = l
        .items
        .iter()
        .map(|item| {
            let mark = match item.task {
                Some(true) => "[x] ",
                Some(false) => "[ ] ",
                None => "",
            };
            let body: String = item
                .blocks
                .iter()
                .map(|b| match b {
                    Block::Paragraph(i) if l.tight => inlines(i),
                    b => block(b),
                })
                .collect();
            format!("<li>{mark}{body}</li>")
        })
        .collect();
    format!("<{tag}{start}>{items}</{tag}>")
}

fn table(t: &Table) -> String {
    let row = |cells: &[Vec<Inline>], tag: &str| {
        let cells: String = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let align = match t.align.get(i) {
                    Some(Align::Center) => " align=\"center\"",
                    Some(Align::Right) => " align=\"right\"",
                    _ => "",
                };
                format!("<{tag}{align}>{}</{tag}>", inlines(c))
            })
            .collect();
        format!("<tr>{cells}</tr>")
    };
    let body: String = t.rows.iter().map(|r| row(r, "td")).collect();
    format!(
        "<table><thead>{}</thead><tbody>{body}</tbody></table>",
        row(&t.head, "th")
    )
}

fn block(b: &Block) -> String {
    match b {
        Block::Paragraph(i) => format!("<p>{}</p>", inlines(i)),
        Block::Heading(n, i) => format!("<h{n}>{}</h{n}>", inlines(i)),
        Block::Code { text, .. } => format!("<pre><code>{}</code></pre>", escape_html(text)),
        Block::Math(f) => format!("<p>{}</p>", escape_html(&f.raw)),
        Block::Quote(blocks) => format!("<blockquote>{}</blockquote>", to_html(blocks)),
        Block::List(l) => list(l),
        Block::Table(t) => table(t),
        Block::Rule => "<hr>".into(),
        Block::Plain(i) => format!("<p style=\"white-space:pre-wrap\">{}</p>", inlines(i)),
        Block::Raw(t) => format!("<div>{}</div>", escape_html(t)),
    }
}

pub fn to_html(blocks: &[Block]) -> String {
    blocks.iter().map(block).collect()
}
