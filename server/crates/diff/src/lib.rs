//! Turns two versions of a file into hunks a reader can be shown, with a cap
//! on how much is carried and counts that cover what the cap left out.

mod gosort;
mod lcs;

use serde::Serialize;

/// Unchanged lines shown on each side of a change.
const CONTEXT: usize = 3;

/// The most bytes of code a hunk's heading carries.
const SECTION_WIDTH: usize = 80;

/// What happened to one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Context,
    Added,
    Removed,
}

/// One row of a hunk. The text carries no sign and no line ending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}

/// A run of changed lines with their context, at a position in each version of
/// the file. The section is the nearest line above it that starts at the left
/// margin, as git's hunk headers show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub section: String,
    pub lines: Vec<Line>,
}

/// The whole comparison. `added` and `removed` count the entire change, and
/// `omitted` the lines past the cap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Diff {
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
    pub omitted: usize,
    pub identical: bool,
}

/// Compares two versions of a file. `max_lines` bounds the lines carried in
/// the hunks, and zero is no bound.
pub fn compute(old: &str, new: &str, max_lines: usize) -> Diff {
    let mut out = Diff::default();
    if old == new {
        out.identical = true;
        return out;
    }
    let (old, new): (Vec<&str>, Vec<&str>) = (
        old.split_inclusive('\n').collect(),
        new.split_inclusive('\n').collect(),
    );
    let changes = lcs::changes(&old, &new);

    let mut emitted = 0;
    // Unchanged lines between two changes of one hunk are not counted here, so
    // new_start after such a hunk is low by that many. The app is matched as it is.
    let (mut new_line, mut old_line) = (0, 0);
    let mut rest = changes.as_slice();
    while let Some(first) = rest.first() {
        // Changes whose context would touch share a hunk.
        let more = rest
            .windows(2)
            .take_while(|w| w[1].start <= w[0].end + 2 * CONTEXT)
            .count();
        let (group, after) = rest.split_at(more + 1);
        rest = after;

        let lead = first.start.min(CONTEXT);
        let from = first.start - lead + 1;
        new_line += first.start - old_line;
        let mut hunk = Hunk {
            old_start: from,
            new_start: new_line - lead + 1,
            section: section(&old, from),
            lines: Vec::new(),
        };
        let mut push = |kind: Kind, lines: &[&str]| {
            for line in lines {
                match kind {
                    Kind::Added => out.added += 1,
                    Kind::Removed => out.removed += 1,
                    Kind::Context => {}
                }
                if max_lines > 0 && emitted >= max_lines {
                    out.omitted += 1;
                    continue;
                }
                emitted += 1;
                hunk.lines.push(Line {
                    kind,
                    text: trim_eol(line).to_owned(),
                });
            }
        };
        let mut last = first.start - lead;
        for c in group {
            push(Kind::Context, &old[last..c.start]);
            push(Kind::Removed, &old[c.start..c.end]);
            push(Kind::Added, &new[c.new_start..c.new_end]);
            last = c.end;
            new_line += c.new_end - c.new_start;
        }
        old_line = last;
        push(Kind::Context, &old[last..old.len().min(last + CONTEXT)]);
        if !hunk.lines.is_empty() {
            out.hunks.push(hunk);
        }
    }
    out
}

/// The heading of a hunk that starts at a 1-based line: the closest line above
/// it that begins with a letter, an underscore or a dollar sign.
fn section(lines: &[&str], from: usize) -> String {
    lines[..from - 1]
        .iter()
        .rev()
        .map(|l| trim_eol(l))
        .find(|l| l.starts_with(|c: char| c == '_' || c == '$' || c.is_ascii_alphabetic()))
        .map(|l| gostd::text::cut(l.trim_end_matches([' ', '\t']), SECTION_WIDTH).to_owned())
        .unwrap_or_default()
}

fn trim_eol(s: &str) -> &str {
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.strip_suffix('\r').unwrap_or(s)
}

#[cfg(test)]
mod tests;
