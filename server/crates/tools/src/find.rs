//! grep: files by name and the lines in them that hold a text.

use crate::args::decode;
use crate::bytes::{Lines, into_text, looks_binary, starts_char};
use crate::path::within;
use crate::truncate::cut;
use crate::walk::{Entry, Step, entries, walk};
use crate::{Outcome, Runner, glob, re2};
use gostd::path::{Identity, base, dir, identity, join};
use regex::bytes::{Regex, RegexBuilder};
use std::fs::{self, File};
use std::io::Write;
use std::ops::ControlFlow;
use tokio_util::sync::CancellationToken;

// Caps on one search. A result that reaches one of them says so.
const MAX_MATCHES: usize = 40;
const MAX_FILES: usize = 60;
pub(crate) const MAX_PER_FILE: usize = 5;
/// Matching sees this much of a line, and the result shows less of it.
const SCAN_CLIP: usize = 4 << 10;
pub(crate) const LINE_CLIP: usize = 200;
const MAX_RELATED: usize = 3;
/// How much of a file is checked for binary content.
pub(crate) const SNIFF: usize = 8192;

/// Passed over when the walk reaches them on its own. A path that is one, or
/// lies inside one, searches it whole.
pub(crate) const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "dist",
    "build",
    "vendor",
    ".venv",
    "target",
];

args! {
    pub struct FindArgs("tools.FindArgs") {
        pub path: String => "path",
        pub name: String => "name",
        pub text: String => "text",
    }
}

enum End {
    Capped,
    Stopped,
}

impl Runner {
    /// Lists files whose name matches and the lines in them that contain the
    /// text. Matching ignores case. It reads the disk until it is done or
    /// cancelled, so it runs on a blocking thread.
    pub fn find(&self, cancel: &CancellationToken, raw: &str) -> Result<Outcome, String> {
        let args: FindArgs = decode("grep", raw)?;
        if args.name.is_empty() && args.text.is_empty() {
            return Err("grep needs name or text".to_owned());
        }
        let mut from = self.root.clone();
        if !args.path.trim().is_empty() {
            from = self.resolve_read(&args.path)?;
            if fs::metadata(&from).is_err() {
                return Err(format!("{}: no such file or folder", args.path));
            }
        }
        if glob::matches(&args.name, "probe").is_err() {
            return Ok(Outcome::text(format!(
                "{} is not a valid name pattern: syntax error in pattern\nuse * for any run of characters",
                args.name
            )));
        }

        let mut f = Finder {
            runner: self,
            hidden: if self.is_spill(&from) {
                None
            } else {
                identity(&self.hidden)
            },
            skipping: !self
                .rel(&from)
                .split('/')
                .any(|part| SKIP_DIRS.contains(&part)),
            text: (!args.text.is_empty()).then(|| matcher(&args.text)),
            name: &args.name,
            base: from,
            lines: Vec::new(),
            files: Vec::new(),
            matches: 0,
            capped: false,
            skipped: Vec::new(),
        };
        let base = f.base.clone();
        let end = walk(&base, &mut |entry| {
            if cancel.is_cancelled() {
                ControlFlow::Break(End::Stopped)
            } else {
                f.visit(entry)
            }
        });
        match end {
            ControlFlow::Break(End::Stopped) => return Ok(Outcome::text("stopped".to_owned())),
            ControlFlow::Break(End::Capped) => f.capped = true,
            ControlFlow::Continue(()) => {}
        }
        let (out, truncated) = cut(&f.render(&args), self.output_limit);
        Ok(Outcome {
            bytes: out.len(),
            output: into_text(out),
            truncated,
            ..Outcome::default()
        })
    }
}

/// Matches a line that contains text as written or, when the text is also an
/// expression, matches it, so punctuation in plain text never causes a miss.
pub(crate) fn matcher(text: &str) -> Matcher {
    let literal = regex::escape(text);
    let build = |expr: &str| {
        RegexBuilder::new(expr)
            .case_insensitive(true)
            .size_limit(256 << 20)
            .nest_limit(5000)
            .build()
    };
    let re = re2::translate(text)
        .and_then(|expr| build(&format!("(?:{literal})|(?:{expr})")).ok())
        .or_else(|| build(&literal).ok())
        .unwrap_or_else(|| Regex::new("[a&&b]").expect("the empty class compiles"));
    Matcher(re)
}

pub(crate) struct Matcher(Regex);

impl Matcher {
    pub fn is_match(&self, line: &str) -> bool {
        // A \B can match nothing inside a character, which is not a place in the
        // text.
        let found = |m: regex::bytes::Match| !m.is_empty() || line.is_char_boundary(m.start());
        match self.0.find(line.as_bytes()) {
            None => false,
            Some(m) => found(m) || self.0.find_iter(line.as_bytes()).any(found),
        }
    }
}

/// The state of one walk.
struct Finder<'a> {
    runner: &'a Runner,
    base: String,
    /// The state folder, which the walk passes over wherever it meets it.
    hidden: Option<Identity>,
    skipping: bool,
    text: Option<Matcher>,
    name: &'a str,

    lines: Vec<Vec<u8>>,
    files: Vec<String>,
    matches: usize,
    capped: bool,
    skipped: Vec<String>,
}

impl Finder<'_> {
    fn visit(&mut self, entry: Entry) -> ControlFlow<End, Step> {
        let Entry { path, name, kind } = entry;
        if kind.is_dir() {
            if self.hidden.is_some() && identity(path) == self.hidden {
                return ControlFlow::Continue(Step::Skip);
            }
            if path != self.base && self.skipping && SKIP_DIRS.contains(&name) {
                if !self.skipped.iter().any(|s| s == name) {
                    self.skipped.push(name.to_owned());
                }
                return ControlFlow::Continue(Step::Skip);
            }
            return ControlFlow::Continue(Step::Into);
        }
        let done = ControlFlow::Continue(Step::Into);
        // Opening a link follows it, so one is taken only when what it points at
        // is inside the project or the folder searched, which is what the call
        // was allowed to read.
        if kind.is_symlink() {
            let inside = |abs: &str| within(&self.runner.root, abs) || within(&self.base, abs);
            if !self.runner.resolve(path).is_ok_and(|abs| inside(&abs)) {
                return done;
            }
        }
        if !self.name.is_empty() && glob::matches(self.name, name) != Ok(true) {
            return done;
        }
        if self.text.is_some() {
            self.scan(path)?;
            return done;
        }
        self.files.push(self.runner.rel(path));
        if self.files.len() >= MAX_FILES {
            return ControlFlow::Break(End::Capped);
        }
        done
    }

    /// Reads one file and keeps the lines that match, up to the per-file cap.
    fn scan(&mut self, path: &str) -> ControlFlow<End> {
        let done = ControlFlow::Continue(());
        let (Some(text), Ok(file)) = (&self.text, File::open(path)) else {
            return done;
        };
        let mut lines = Lines::new(file);
        if !lines.peek(SNIFF).is_ok_and(|head| !looks_binary(head)) {
            return done;
        }
        let rel = self.runner.rel(path);
        let (mut number, mut in_file) = (0, 0);
        while let Ok(Some(line)) = lines.next(SCAN_CLIP) {
            number += 1;
            let line = line.text;
            let matched = match std::str::from_utf8(line) {
                Ok(line) => text.is_match(line),
                // Matched as one U+FFFD each, which is what a pattern may ask for.
                Err(_) => text.is_match(&gostd::lossy(line)),
            };
            if !matched {
                continue;
            }
            if in_file == 0 {
                self.files.push(rel.clone());
            }
            in_file += 1;
            self.matches += 1;
            let mut out = format!("{rel}:{number}: ").into_bytes();
            out.extend(clip(line));
            self.lines.push(out);
            if self.matches >= MAX_MATCHES {
                return ControlFlow::Break(End::Capped);
            }
            if in_file >= MAX_PER_FILE {
                self.lines
                    .push(format!("{rel}: more matches in this file").into_bytes());
                break;
            }
        }
        done
    }

    /// The matches, the counts, the folders passed over and the related files.
    fn render(&self, args: &FindArgs) -> Vec<u8> {
        let mut out = Vec::new();
        let mut put = |line: &[u8]| {
            out.extend_from_slice(line);
            out.push(b'\n');
        };
        let by_name = self.text.is_none();
        if by_name {
            self.files.iter().for_each(|f| put(f.as_bytes()));
        } else {
            self.lines.iter().for_each(|l| put(l));
        }
        if !self.files.is_empty() {
            put(b"");
        }
        let files = count(self.files.len(), "file", "files");
        let summary = if by_name && self.files.is_empty() {
            format!("no file named {}", args.name)
        } else if by_name {
            files
        } else if self.matches > 0 {
            format!("{} in {files}", count(self.matches, "match", "matches"))
        } else if self.name.is_empty() {
            format!("no match for {}", args.text)
        } else {
            format!(
                "no line matching {} in a file named {}",
                args.text, args.name
            )
        };
        put(summary.as_bytes());
        if self.capped {
            put(b"stopped at the limit, narrow the search with name or path");
        }
        if !self.skipped.is_empty() {
            let _ = writeln!(
                out,
                "passed over {}: give one as path to search inside it",
                self.skipped.join(", ")
            );
        }
        let related = self.related();
        if !related.is_empty() {
            let _ = writeln!(out, "related files: {}", related.join(", "));
        }
        while out.ends_with(b"\n") {
            out.pop();
        }
        out
    }

    /// Files beside a match whose stem is the same as its own. Only a search
    /// that fell in one or two files has any.
    fn related(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.text.is_none() || self.files.len() > 2 {
            return out;
        }
        for hit in &self.files {
            let folder = dir(&join(&[&self.runner.root, hit]));
            for (name, kind) in entries(&folder) {
                if kind.is_dir() || stem(&name) != stem(base(hit)) {
                    continue;
                }
                let rel = self.runner.rel(&join(&[&folder, &name]));
                if self.files.contains(&rel) || out.contains(&rel) {
                    continue;
                }
                out.push(rel);
                if out.len() >= MAX_RELATED {
                    return out;
                }
            }
        }
        out
    }
}

/// The name up to the first dot, so Chat.module.css stems to Chat.
fn stem(name: &str) -> &str {
    match name.find('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

/// Trims the indentation and keeps the head of a long line.
pub(crate) fn clip(line: &[u8]) -> Vec<u8> {
    let line = gostd::trim_bytes(line);
    if line.len() <= LINE_CLIP {
        return line.to_vec();
    }
    let mut at = LINE_CLIP;
    while at > 0 && !starts_char(line[at]) {
        at -= 1;
    }
    [&line[..at], b" ..."].concat()
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
