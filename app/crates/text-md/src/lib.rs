//! Markdown and TeX for model output, which is untrusted and usually half
//! written. Parsing never panics: an unclosed fence, a lone dollar or a table
//! missing its body stays literal text.

mod extract;
mod html;
mod links;
mod parse;
mod plain;

pub use html::{escape_html, to_html};
pub use links::{BARE, CODE, FileRef, IMAGE, TEXT, file_target, safe_url};
pub use parse::parse;
pub use plain::plain;

use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    /// `lang` is the label, empty when the fence named none that can be shown.
    Code {
        lang: String,
        text: String,
    },
    /// A display formula on a line of its own.
    Math(Formula),
    Quote(Vec<Block>),
    List(List),
    Table(Table),
    Rule,
    /// Markup the model wrote as a block, shown as the text it is.
    Raw(String),
    /// Typed text, whose spaces and line breaks are kept.
    Plain(Vec<Inline>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct List {
    /// The first number of an ordered list.
    pub start: Option<u64>,
    pub tight: bool,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Set for a task item: whether it is ticked.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub align: Vec<Align>,
    pub head: Vec<Vec<Inline>>,
    pub rows: Vec<Vec<Vec<Inline>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    pub tex: String,
    /// The formula with its delimiters, as written.
    pub raw: String,
    pub display: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// An http, https, mailto or relative address.
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Arc<Link>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String, Style),
    Break,
    Math(Formula, Style),
    /// A named file. `code` draws it as a chip.
    File {
        file: FileRef,
        label: String,
        code: bool,
        style: Style,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// False draws file names as the text they are rather than as links.
    pub files: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { files: true }
    }
}
