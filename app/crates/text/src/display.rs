//! What a laid-out block paints. Coordinates are relative to the block's top
//! left corner.

use crate::math::MathLayout;
use crate::style::Ink;
use gpui::{ShapedLine, SharedString};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Link(SharedString),
    File { path: SharedString, line: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    File,
    FileCode,
    FileImage,
    FileText,
    Check,
}

/// Glyphs on one line in one style.
#[derive(Clone)]
pub struct Run {
    pub x: f32,
    pub baseline: f32,
    pub width: f32,
    /// The line box holding the run, for selection.
    pub top: f32,
    pub height: f32,
    pub line: ShapedLine,
    pub text: SharedString,
    /// For the record of painted text: how far before `x` the tabs that lead
    /// it begin, or `None` for a list number, which a page draws without text.
    pub recorded: Option<f32>,
    pub ink: Ink,
    pub underline: bool,
    pub strike: bool,
    pub strong: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<SharedString>,
    /// Bytes of the block's text the run draws.
    pub range: Range<usize>,
}

#[derive(Clone)]
pub enum Item {
    Quad {
        rect: Rect,
        fill: Option<Ink>,
        radius: f32,
        border: Option<Ink>,
    },
    Run(Box<Run>),
    Math {
        x: f32,
        baseline: f32,
        em: f32,
        math: Arc<MathLayout>,
        ink: Ink,
        top: f32,
        height: f32,
        range: Range<usize>,
    },
    Icon {
        rect: Rect,
        icon: Icon,
        ink: Ink,
    },
    /// Where the next token of a stream will land.
    Caret(Rect),
    /// Content wider than its box, scrolled sideways inside it.
    Scroll {
        id: usize,
        view: Rect,
        width: f32,
        items: Vec<Item>,
    },
    Copy {
        rect: Rect,
        code: usize,
    },
    Hit {
        rect: Rect,
        action: Action,
    },
}

impl Item {
    pub fn shift(&mut self, dx: f32, dy: f32) {
        match self {
            Item::Quad { rect, .. }
            | Item::Icon { rect, .. }
            | Item::Caret(rect)
            | Item::Copy { rect, .. }
            | Item::Hit { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            Item::Run(run) => {
                run.x += dx;
                run.baseline += dy;
                run.top += dy;
            }
            Item::Math {
                x, baseline, top, ..
            } => {
                *x += dx;
                *baseline += dy;
                *top += dy;
            }
            Item::Scroll { view, items, .. } => {
                view.x += dx;
                view.y += dy;
                for item in items {
                    item.shift(dx, dy);
                }
            }
        }
    }
}
