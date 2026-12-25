//! Geometry of a point over a layout, the HTML of a part of one, and the
//! clipboard.

use crate::display::{Item, Run};
use crate::doc::DocLayout;
use gpui::{App, Pixels, Point, px};
use std::collections::HashMap;
use std::ops::Range;
use text_md::{Block, escape_html};

/// The runs of a block, each with how far a sideways scroll has moved it.
fn runs<'a>(
    items: &'a [Item],
    block: usize,
    by: f32,
    scroll: &HashMap<(usize, usize), f32>,
    out: &mut Vec<(&'a Run, f32)>,
) {
    for item in items {
        match item {
            Item::Run(run) => out.push((run, by)),
            Item::Scroll {
                id,
                view,
                width,
                items,
            } => {
                let max = (width - view.w).max(0.0);
                let by = scroll
                    .get(&(block, *id))
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, max);
                runs(items, block, by, scroll, out);
            }
            _ => {}
        }
    }
}

/// The offset of the document's text nearest to `at`, relative to the layout.
pub fn index_at(
    layout: &DocLayout,
    at: Point<Pixels>,
    scroll: &HashMap<(usize, usize), f32>,
) -> usize {
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    let Some(first) = layout.blocks.first() else {
        return 0;
    };
    if y < first.y {
        return 0;
    }
    if y >= layout.height {
        return layout.text_len;
    }
    let i = layout
        .blocks
        .partition_point(|b| b.y <= y)
        .saturating_sub(1);
    let placed = &layout.blocks[i];
    let y = y - placed.y;
    let mut found = Vec::new();
    runs(&placed.layout.items, i, 0.0, scroll, &mut found);
    let apart = |v: f32, a: f32, b: f32| (a - v).max(v - b).max(0.0);
    let nearest = found.iter().min_by(|a, b| {
        let key = |(r, by): &(&Run, f32)| {
            let left = r.x - by;
            (
                apart(y, r.top, r.top + r.height),
                apart(x, left, left + r.width),
            )
        };
        let (ka, kb) = (key(a), key(b));
        ka.0.total_cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    let Some(&(run, by)) = nearest else {
        return placed.start;
    };
    let x = x + by;
    let local = if y < run.top {
        run.range.start
    } else if y >= run.top + run.height {
        run.range.end
    } else if run.range.len() == run.text.len() {
        run.range.start + run.line.closest_index_for_x(px(x - run.x))
    } else if x < run.x + run.width / 2.0 {
        run.range.start
    } else {
        run.range.end
    };
    placed.start + local.min(placed.layout.text.len())
}

/// The text of every code block, in order.
pub fn code_blocks(blocks: &[Block]) -> Vec<&str> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Code { text, .. } => out.push(text.as_str()),
            Block::Quote(inner) => out.extend(code_blocks(inner)),
            Block::List(list) => {
                for item in &list.items {
                    out.extend(code_blocks(&item.blocks));
                }
            }
            _ => {}
        }
    }
    out
}

/// Only web and mail addresses may leave the app.
pub fn external(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http:", "https:", "mailto:"]
        .iter()
        .any(|s| lower.starts_with(s))
}

/// A selected part of one block as HTML, with the styles of its runs.
fn part_html(layout: &DocLayout, i: usize, from: usize, to: usize) -> String {
    let placed = &layout.blocks[i];
    let text = &placed.layout.text;
    let mut found = Vec::new();
    runs(&placed.layout.items, i, 0.0, &HashMap::new(), &mut found);
    let mut found: Vec<&Run> = found.into_iter().map(|f| f.0).collect();
    found.sort_by_key(|r| r.range.start);
    let mut out = String::new();
    let mut at = text.floor_char_boundary(from);
    let to = text.floor_char_boundary(to);
    let plain = |s: &str| escape_html(s).replace('\n', "<br>");
    for run in found {
        let (a, b) = (
            text.floor_char_boundary(run.range.start).max(at),
            text.floor_char_boundary(run.range.end).min(to),
        );
        if a >= b {
            continue;
        }
        out.push_str(&plain(&text[at..a]));
        let mut piece = plain(&text[a..b]);
        let pre = matches!(placed.source, Block::Code { .. });
        for (on, tag) in [
            (run.code && !pre, "code"),
            (run.strike, "del"),
            (run.italic && !pre, "em"),
            (run.strong, "strong"),
        ] {
            if on {
                piece = format!("<{tag}>{piece}</{tag}>");
            }
        }
        if let Some(url) = &run.link {
            piece = format!("<a href=\"{}\">{piece}</a>", escape_html(url));
        }
        out.push_str(&piece);
        at = b;
    }
    out.push_str(&plain(&text[at..to.max(at)]));
    match placed.source {
        Block::Code { .. } => format!("<pre><code>{}</code></pre>", out.replace("<br>", "\n")),
        _ => format!("<p>{out}</p>"),
    }
}

/// The plain text and HTML of a range of a layout.
pub fn copy_of(layout: &DocLayout, range: Range<usize>) -> (String, String) {
    let mut html = String::new();
    for (i, placed) in layout.blocks.iter().enumerate() {
        let end = placed.start + placed.layout.text.len();
        if range.end <= placed.start || range.start >= end {
            continue;
        }
        if range.start <= placed.start && range.end >= end {
            html.push_str(&text_md::to_html(std::slice::from_ref(&placed.source)));
        } else {
            let from = range.start.saturating_sub(placed.start);
            html.push_str(&part_html(layout, i, from, range.end - placed.start));
        }
    }
    (layout.text(range.start, range.end), html)
}

/// Puts both forms on the clipboard.
#[cfg(target_os = "macos")]
pub fn write_rich(plain: &str, html: &str, cx: &mut App) {
    // The system pasteboard belongs to a running application. A headless one,
    // as in a test, has its platform's own clipboard.
    if !owns_pasteboard() {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(plain.to_string()));
        return;
    }
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: the type constants are static strings owned by AppKit.
    unsafe {
        board.setString_forType(&NSString::from_str(plain), NSPasteboardTypeString);
        board.setString_forType(&NSString::from_str(html), NSPasteboardTypeHTML);
    }
}

#[cfg(target_os = "macos")]
fn owns_pasteboard() -> bool {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::MainThreadMarker;
    !cfg!(feature = "headless")
        && MainThreadMarker::new()
            .is_some_and(|main| NSApplication::sharedApplication(main).isRunning())
}

#[cfg(not(target_os = "macos"))]
pub fn write_rich(plain: &str, _: &str, cx: &mut App) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(plain.to_string()));
}
