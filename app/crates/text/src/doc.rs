//! A whole reply laid out. It is plain data, so it is built on any thread, and
//! a new one reuses every block that did not change.

use crate::block::{BlockLayout, Defer, Params, layout_block};
use crate::display::Item;
use crate::flow::Shaper;
use gpui::{TextSystem, WindowTextSystem};
use std::sync::Arc;
use text_md::Block;

pub struct Placed {
    pub y: f32,
    /// Where the block's text starts in the document's.
    pub start: usize,
    pub source: Block,
    pub layout: Arc<BlockLayout>,
}

pub struct DocLayout {
    pub params: Params,
    pub height: f32,
    pub blocks: Vec<Placed>,
    pub text_len: usize,
}

/// Between two blocks in the document's text.
pub const BLOCK_GAP: &str = "\n\n";

impl DocLayout {
    pub fn new(
        system: &Arc<TextSystem>,
        blocks: Vec<Block>,
        params: Params,
        previous: Option<&DocLayout>,
    ) -> DocLayout {
        DocLayout::build(system, blocks, params, previous, Defer::Nothing)
    }

    /// [`DocLayout::new`], leaving to the caller the colouring `defer` names.
    pub(crate) fn build(
        system: &Arc<TextSystem>,
        blocks: Vec<Block>,
        params: Params,
        previous: Option<&DocLayout>,
        defer: Defer,
    ) -> DocLayout {
        // A text system of its own, so its line cache goes when the call ends.
        let own = WindowTextSystem::new(system.clone());
        let shaper = Shaper {
            system: &own,
            mono: params.mono.clone(),
        };
        let previous = previous.filter(|p| p.params == params);
        let mut placed = Vec::with_capacity(blocks.len());
        let (mut y, mut start, mut margin) = (0.0, 0, 0.0f32);
        // Raw text is not an element, so the margins it drops at
        // either end are those of the outermost blocks that are not raw.
        let element = |b: &Block| !matches!(b, Block::Raw(_));
        let first = blocks.iter().position(element).unwrap_or(0);
        let last = blocks.iter().rposition(element).unwrap_or(0);
        for (i, source) in blocks.into_iter().enumerate() {
            let before = previous.and_then(|p| p.blocks.get(i));
            let layout = match before {
                Some(b) if b.source == source && b.layout.plain.is_empty() => b.layout.clone(),
                _ => Arc::new(layout_block(
                    &shaper,
                    &source,
                    &params,
                    before.map(|b| &*b.layout),
                    defer,
                )),
            };
            if i > 0 {
                let top = if i == first { 0.0 } else { layout.margin_top };
                y += margin.max(top);
                start += BLOCK_GAP.len();
            }
            let (height, len) = (layout.height, layout.text.len());
            margin = if i >= last { 0.0 } else { layout.margin_bottom };
            placed.push(Placed {
                y,
                start,
                source,
                layout,
            });
            y += height;
            start += len;
        }
        DocLayout {
            params,
            height: y,
            blocks: placed,
            text_len: start,
        }
    }

    /// The text between two offsets of the document.
    pub fn text(&self, from: usize, to: usize) -> String {
        let mut out = String::new();
        for (i, block) in self.blocks.iter().enumerate() {
            let text = &block.layout.text;
            let gap = if i > 0 { BLOCK_GAP } else { "" };
            let at = block.start - gap.len();
            for (base, part) in [(at, gap), (block.start, text.as_str())] {
                let a = part.floor_char_boundary(from.saturating_sub(base));
                let b = part.floor_char_boundary(to.saturating_sub(base));
                out.push_str(&part[a..b]);
            }
        }
        out
    }
}

/// One visual line of text, for comparison with another renderer.
#[derive(Debug)]
pub struct VisualLine {
    /// The drawn characters without white space.
    pub text: String,
    pub left: f32,
    pub right: f32,
    /// The middle of the glyphs' ascent and descent.
    pub middle: f32,
}

impl DocLayout {
    /// The first line's baseline, from the top of the reply.
    pub fn first_baseline(&self) -> Option<f32> {
        fn first(items: &[Item]) -> Option<f32> {
            items.iter().find_map(|item| match item {
                Item::Run(run) => Some(run.baseline),
                Item::Scroll { items, .. } => first(items),
                _ => None,
            })
        }
        self.blocks
            .iter()
            .find_map(|b| Some(b.y + first(&b.layout.items)?))
    }

    /// How far right the text reaches, for a box that fits a message.
    pub fn text_width(&self) -> f32 {
        fn widest(items: &[Item]) -> f32 {
            items.iter().fold(0.0, |max, item| match item {
                Item::Run(run) => max.max(run.x + run.width),
                Item::Quad { rect, .. } => max.max(rect.x + rect.w),
                _ => max,
            })
        }
        self.blocks
            .iter()
            .fold(0.0, |max, b| max.max(widest(&b.layout.items)))
    }

    pub fn visual_lines(&self) -> Vec<VisualLine> {
        fn walk(items: &[Item], y: f32, out: &mut Vec<VisualLine>) {
            for item in items {
                match item {
                    Item::Run(run) if !run.range.is_empty() => {
                        let text: String =
                            run.text.chars().filter(|c| !c.is_whitespace()).collect();
                        if text.is_empty() {
                            continue;
                        }
                        let ascent = f32::from(run.line.ascent).round();
                        let descent = f32::from(run.line.descent).abs().round();
                        let middle = y + run.baseline - (ascent - descent) / 2.0;
                        let lead = run.text.len() - run.text.trim_start().len();
                        let tail = run.text.trim_end().len();
                        let left = run.x + f32::from(run.line.x_for_index(lead));
                        let right = run.x + f32::from(run.line.x_for_index(tail));
                        match out.last_mut() {
                            Some(l)
                                if (l.middle - middle).abs() <= 8.0 && left >= l.right - 4.0 =>
                            {
                                l.text.push_str(&text);
                                l.right = l.right.max(right);
                            }
                            _ => out.push(VisualLine {
                                text,
                                left,
                                right,
                                middle,
                            }),
                        }
                    }
                    Item::Scroll { items, .. } => walk(items, y, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for block in &self.blocks {
            walk(&block.layout.items, block.y, &mut out);
        }
        out
    }
}
