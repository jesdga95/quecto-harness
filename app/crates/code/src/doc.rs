//! The lines a block shows, with their numbers and their colours.

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use client::GitHunk;
use client::protocol::DiffKind;
use state::patch::hunk_header;
use text_highlight::{Highlighter, Spans, highlight};

/// How a row is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Line,
    Added,
    Removed,
    /// A diff hunk's header, with its index among the hunks.
    Hunk(usize),
    /// A line under the code, such as what was left out.
    Foot,
    /// The folded middle of a write, which opens on a click.
    Fold,
    /// Lines of a terminal log: what was run, what failed, what is beside it.
    Prompt,
    Bad,
    Muted,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub kind: Kind,
    pub number: Option<u32>,
    pub text: String,
}

impl Row {
    pub(crate) fn new(kind: Kind, number: Option<u32>, text: impl Into<String>) -> Row {
        Row {
            kind,
            number,
            text: text.into(),
        }
    }

    pub(crate) fn is_code(&self) -> bool {
        matches!(
            self.kind,
            Kind::Line | Kind::Added | Kind::Removed | Kind::Prompt | Kind::Bad | Kind::Muted
        )
    }
}

/// Above this many rows, colouring leaves the main thread.
const INLINE: usize = 300;

/// How the code rows are coloured.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Colour {
    None,
    /// As one text, so a comment or string carries across lines.
    Whole(&'static str),
    /// Each line alone, since its neighbours may not be in the file.
    Each(&'static str),
}

#[derive(Debug)]
pub struct Doc {
    rows: Vec<Row>,
    colour: Colour,
    spans: OnceLock<Vec<Spans>>,
    started: AtomicBool,
    /// The row with the most columns, with tabs expanded, shaped to size the track.
    pub(crate) widest: usize,
    pub(crate) digits: usize,
    id: u64,
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The columns between tab stops.
pub(crate) const TAB: usize = 4;

/// A rough width in columns: a tab reaches the next stop, and wide East
/// Asian characters and emoji take two.
pub(crate) fn columns(text: &str) -> usize {
    text.chars().fold(0, |at, c| match c {
        '\t' => at + TAB - at % TAB,
        c if (c as u32) < 0x1100 => at + 1,
        c if matches!(c as u32,
            0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f | 0xff00..=0xff60 | 0x1f300..=0x1faff | 0x20000..=0x3fffd) =>
        {
            at + 2
        }
        _ => at + 1,
    })
}

impl Doc {
    fn build(rows: Vec<Row>, colour: Colour) -> Doc {
        let mut columns_most = 0;
        let mut widest = 0;
        let mut digits = 1;
        for (i, row) in rows.iter().enumerate() {
            let c = columns(&row.text);
            if c > columns_most {
                columns_most = c;
                widest = i;
            }
            if let Some(n) = row.number {
                digits = digits.max(n.checked_ilog10().unwrap_or(0) as usize + 1);
            }
        }
        Doc {
            rows,
            colour,
            spans: OnceLock::new(),
            started: AtomicBool::new(false),
            widest,
            digits,
            id: next_id(),
        }
    }

    /// Rows as given, uncoloured.
    pub fn from_rows(rows: Vec<Row>) -> Doc {
        Doc::build(rows, Colour::None)
    }

    /// Text shown as it is, line by line.
    pub fn plain(text: &str) -> Doc {
        Doc::from_rows(
            text.split('\n')
                .map(|l| Row::new(Kind::Line, None, l))
                .collect(),
        )
    }

    /// A file's source, numbered from one.
    pub fn source(text: &str, language: &'static str) -> Doc {
        let text = text.strip_suffix('\n').unwrap_or(text);
        let rows = text
            .split('\n')
            .enumerate()
            .map(|(i, l)| Row::new(Kind::Line, Some(i as u32 + 1), l))
            .collect();
        Doc::build(rows, Colour::Whole(language))
    }

    /// What `read` answered: numbered lines, then possibly a line saying what
    /// was left off.
    pub fn read(output: &str, path: &str) -> Doc {
        let mut rows = Vec::new();
        let mut trailing = false;
        let output = output.strip_suffix('\n').unwrap_or(output);
        for line in output.split('\n') {
            let numbered = line.split_once('\t').and_then(|(head, code)| {
                let head = head.trim_start();
                (!head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| Some((head.parse::<u32>().ok()?, code)))
                    .flatten()
            });
            match numbered {
                Some((n, code)) if !trailing => rows.push(Row::new(Kind::Line, Some(n), code)),
                _ => {
                    trailing = true;
                    rows.push(Row::new(Kind::Foot, None, line));
                }
            }
        }
        Doc::build(rows, Colour::Whole(crate::language_of_path(path)))
    }

    /// One unified patch: each hunk's header and lines, and what was left out.
    pub fn diff(hunks: &[GitHunk], omitted: i64, path: &str) -> Doc {
        let mut rows = Vec::new();
        for (h, hunk) in hunks.iter().enumerate() {
            rows.push(Row::new(Kind::Hunk(h), None, hunk_header(hunk)));
            let mut old = hunk.old_start;
            let mut new = hunk.new_start;
            for line in &hunk.lines {
                let (kind, number) = match line.kind {
                    DiffKind::Removed => {
                        old += 1;
                        (Kind::Removed, old - 1)
                    }
                    DiffKind::Added => {
                        new += 1;
                        (Kind::Added, new - 1)
                    }
                    _ => {
                        old += 1;
                        new += 1;
                        (Kind::Line, new - 1)
                    }
                };
                let text = line.text.strip_suffix('\r').unwrap_or(&line.text);
                rows.push(Row::new(kind, u32::try_from(number).ok(), text));
            }
        }
        if omitted > 0 {
            let said = format!("{omitted} more lines, not shown");
            rows.push(Row::new(Kind::Foot, None, said));
        }
        Doc::build(rows, Colour::Each(crate::language_of_path(path)))
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// True when colouring is still to be done off the main thread. Claims the
    /// job, so it is true once.
    pub(crate) fn claim_colouring(&self) -> bool {
        if matches!(
            self.colour,
            Colour::None | Colour::Whole("") | Colour::Each("")
        ) {
            return false;
        }
        // A grammar not yet read takes too long for this thread.
        let ready = match self.colour {
            Colour::Whole(language) | Colour::Each(language) => {
                Highlighter::new(language).ready("")
            }
            Colour::None => true,
        };
        if self.rows.len() <= INLINE && ready {
            self.colour_now();
            return false;
        }
        !self.started.swap(true, Ordering::Relaxed)
    }

    /// Colours every row. Long documents call this on a background thread.
    pub fn colour_now(&self) {
        if let Colour::Whole(language) | Colour::Each(language) = self.colour {
            Highlighter::new(language).prepare("");
        }
        self.spans.get_or_init(|| match self.colour {
            Colour::None => Vec::new(),
            Colour::Each(language) => self
                .rows
                .iter()
                .map(|r| {
                    if r.is_code() {
                        highlight(&r.text, language)
                    } else {
                        Spans::new()
                    }
                })
                .collect(),
            Colour::Whole(language) => whole(&self.rows, language),
        });
    }

    pub(crate) fn spans(&self, row: usize) -> &[(Range<usize>, text_highlight::Token)] {
        self.spans
            .get()
            .and_then(|s| s.get(row))
            .map_or(&[], Vec::as_slice)
    }
}

/// Colours the code rows as one text and cuts the result back into lines.
fn whole(rows: &[Row], language: &str) -> Vec<Spans> {
    let mut code = String::new();
    let mut starts = Vec::with_capacity(rows.len());
    for row in rows {
        starts.push(code.len());
        if row.is_code() {
            code.push_str(&row.text);
            code.push('\n');
        }
    }
    let mut out = vec![Spans::new(); rows.len()];
    let mut row = 0;
    for (range, token) in highlight(&code, language) {
        while row + 1 < rows.len() && starts[row + 1] <= range.start {
            row += 1;
        }
        let mut at = row;
        while at < rows.len() && starts[at] < range.end {
            if rows[at].is_code() {
                let base = starts[at];
                let from = range.start.saturating_sub(base);
                let to = (range.end - base).min(rows[at].text.len());
                if from < to {
                    out[at].push((from..to, token));
                }
            }
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use client::protocol::DiffLine;
    use text_highlight::Token;

    fn line(kind: DiffKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            text: text.into(),
        }
    }

    #[test]
    fn a_language_not_yet_read_is_coloured_off_the_main_thread() {
        let first = Doc::source("local x = 1", "lua");
        assert!(first.claim_colouring());
        assert!(first.spans(0).is_empty());
        first.colour_now();
        assert!(!first.spans(0).is_empty());
        let next = Doc::source("local y = 2", "lua");
        assert!(!next.claim_colouring());
        assert!(!next.spans(0).is_empty());
    }

    #[test]
    fn read_output_splits_numbers_from_code_and_the_trailer() {
        let doc = Doc::read(
            "     1\tfn a() {}\n     2\t\t/* x\n... 3 more lines\n",
            "a.rs",
        );
        let rows = doc.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[1].number, rows[1].text.as_str()), (Some(2), "\t/* x"));
        assert_eq!(rows[2].kind, Kind::Foot);
    }

    #[test]
    fn diff_rows_are_numbered_by_the_side_they_stand_on() {
        let hunk = GitHunk {
            old_start: 9,
            old_lines: 2,
            new_start: 9,
            new_lines: 2,
            section: String::new(),
            lines: vec![
                line(DiffKind::Context, "a\r"),
                line(DiffKind::Removed, "b"),
                line(DiffKind::Added, "c"),
            ],
        };
        let doc = Doc::diff(&[hunk], 4, "x.txt");
        let rows: Vec<_> = doc
            .rows()
            .iter()
            .map(|r| (r.number, r.text.as_str()))
            .collect();
        assert_eq!(rows[0].1, "@@ -9,2 +9,2 @@");
        assert_eq!(
            &rows[1..4],
            &[(Some(9), "a"), (Some(10), "b"), (Some(10), "c")]
        );
        assert_eq!(rows[4].1, "4 more lines, not shown");
    }

    #[test]
    fn a_comment_colours_every_line_it_crosses() {
        let doc = Doc::source("/* one\ntwo */\nlet a = 1;", "rust");
        doc.colour_now();
        assert_eq!(doc.spans(1), &[(0..6, Token::Comment)]);
    }
}
