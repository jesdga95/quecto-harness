//! edit: exact replacements in one file.

use crate::args::decode;
use crate::bytes::looks_binary;
use crate::find::SNIFF;
use crate::read::MAX_READABLE;
use crate::write::{Snapshot, count_lines, line_counts, snapshot};
use crate::{Outcome, Runner};
use memchr::memmem;
use std::fs;
use std::os::unix::fs::PermissionsExt;

args! {
    /// One file and the replacements to make in it. A call that names one
    /// replacement at the top level is read as a list of one.
    pub struct ReplaceInFileArgs("tools.ReplaceInFileArgs") {
        pub path: String => "path",
        pub edits: Vec<Replacement> => "edits",
        pub old_string: String => "old_string",
        pub new_string: String => "new_string",
        pub replace_all: bool => "replace_all",
    }

    pub struct Replacement("tools.Replacement") {
        pub old_string: String => "old_string",
        pub new_string: String => "new_string",
        pub replace_all: bool => "replace_all",
    }
}

impl Runner {
    /// Makes the replacements in order. One must match once unless all were asked for,
    /// since too little context would otherwise change whichever came first. Those
    /// that match are applied and the rest are reported.
    pub fn replace_in_file(&self, raw: &str) -> Result<Outcome, String> {
        let args: ReplaceInFileArgs = decode("edit", raw)?;
        let arg = args.path;
        if arg.is_empty() {
            return Err("edit needs a path".to_owned());
        }
        let mut edits = args.edits;
        if edits.is_empty() && !(args.old_string.is_empty() && args.new_string.is_empty()) {
            edits.push(Replacement {
                old_string: args.old_string,
                new_string: args.new_string,
                replace_all: args.replace_all,
            });
        }
        match edits.as_slice() {
            [] => {
                return Err(
                    "edit needs edits, a list of replacements: to create a file, use write"
                        .to_owned(),
                );
            }
            [one] if one.old_string.is_empty() => {
                return Err("edit needs old_string: to create a file, use write".to_owned());
            }
            [one] if one.old_string == one.new_string => {
                return Err(format!(
                    "old_string and new_string are the same, so {arg} is already what you asked for"
                ));
            }
            _ => {}
        }
        let path = self.resolve(&arg)?;
        let info = fs::metadata(&path).map_err(|_| format!("{arg}: no such file"))?;
        if info.is_dir() {
            return Err(format!("{arg} is a directory"));
        }
        if info.len() > MAX_READABLE {
            return Err(format!(
                "{arg} is {} MB, too large to edit",
                info.len() >> 20
            ));
        }
        self.check_seen(&arg, &path, &info)?;

        let binary = || format!("{arg} looks like a binary file, not edited");
        let unreadable = || format!("read {arg}: check the permissions on the file");
        let before = snapshot(&path);
        let content = match &before {
            Snapshot::Binary => return Err(binary()),
            Snapshot::New => return Err(unreadable()),
            Snapshot::Text(content) => content.clone(),
            Snapshot::Large => {
                let content = fs::read(&path).map_err(|_| unreadable())?;
                if looks_binary(&content[..content.len().min(SNIFF)]) {
                    return Err(binary());
                }
                content
            }
        };

        // read shows a CRLF file with LF endings, so text copied from it is
        // matched against the file with its endings folded the same way.
        let crlf = all_crlf(&content);
        let mut text = if crlf {
            replaced(&content, b"\r\n", b"\n")
        } else {
            content
        };

        let total = edits.len();
        let (mut done, mut failed) = (Vec::new(), Vec::new());
        for (i, edit) in edits.into_iter().enumerate() {
            let Replacement {
                mut old_string,
                mut new_string,
                replace_all,
            } = edit;
            if crlf {
                old_string = old_string.replace("\r\n", "\n");
                new_string = new_string.replace("\r\n", "\n");
            }
            let (old, new) = (old_string.as_bytes(), new_string.as_bytes());
            match replace_once(&text, &arg, old, new, replace_all) {
                Ok(Some((next, summary))) => {
                    text = next;
                    done.push(summary);
                }
                Ok(None) => {}
                Err(e) if total == 1 => return Err(e),
                Err(e) => failed.push(format!("{}: {e}", i + 1)),
            }
        }
        if done.is_empty() {
            return Err(if failed.is_empty() {
                format!(
                    "every old_string matches its new_string, so {arg} is already what you asked for"
                )
            } else {
                format!(
                    "no replacement was applied to {arg}:\n{}",
                    failed.join("\n")
                )
            });
        }

        if crlf {
            text = replaced(&text, b"\n", b"\r\n");
        }
        config::write_atomic_no_sync(&path, &text, info.permissions().mode() & 0o777)
            .map_err(|e| format!("write {arg}: {e}"))?;
        self.note_file(&path);

        let rel = self.rel(&path);
        let mut output = if total == 1 {
            format!("edited {rel} {}", done[0])
        } else {
            format!(
                "edited {rel}: {} of {total} replacements applied, {}",
                done.len(),
                done.join("; ")
            )
        };
        if !failed.is_empty() {
            output += &format!("\nnot applied:\n{}", failed.join("\n"));
        }
        Ok(Outcome {
            output,
            bytes: text.len(),
            meta: line_counts(&before, &text),
            ..Outcome::default()
        })
    }
}

/// Makes one replacement and describes where it landed. None when the old and
/// new text are the same.
fn replace_once(
    text: &[u8],
    name: &str,
    old: &[u8],
    new: &[u8],
    all: bool,
) -> Result<Option<(Vec<u8>, String)>, String> {
    if old.is_empty() {
        return Err("old_string is empty".to_owned());
    }
    if old == new {
        return Ok(None);
    }
    let found: Vec<usize> = memmem::find_iter(text, old).collect();
    let summary = match found.as_slice() {
        [] => {
            return Err(format!(
                "old_string is not in {name}: read the file and copy the text exactly, whitespace included"
            ));
        }
        [at] => format!(
            "at line {} (-{} +{})",
            line_at(text, *at),
            count_lines(old),
            count_lines(new)
        ),
        many => {
            let lines: Vec<String> = many
                .iter()
                .take(10)
                .map(|at| line_at(text, *at).to_string())
                .collect();
            let (last, rest) = lines
                .split_last()
                .map_or(("", &[][..]), |(l, r)| (l.as_str(), r));
            let lines = format!("{} and {last}", rest.join(", "));
            let n = many.len();
            if !all {
                return Err(format!(
                    "old_string appears {n} times in {name}, at lines {lines}: include more of the surrounding lines so it matches once, or set replace_all to change every one"
                ));
            }
            format!("in {n} places, at lines {lines}")
        }
    };
    Ok(Some((replaced(text, old, new), summary)))
}

fn replaced(text: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    for at in memmem::find_iter(text, old) {
        out.extend_from_slice(&text[from..at]);
        out.extend_from_slice(new);
        from = at + old.len();
    }
    out.extend_from_slice(&text[from..]);
    out
}

/// Whether every line ends in CRLF. A file that mixes the two is matched as it
/// stands, since folding it could not be undone.
fn all_crlf(s: &[u8]) -> bool {
    let n = memmem::find_iter(s, b"\r\n").count();
    n > 0 && n == memchr::memchr_iter(b'\n', s).count()
}

/// The line a position is on, counted from 1.
fn line_at(text: &[u8], at: usize) -> usize {
    memchr::memchr_iter(b'\n', &text[..at]).count() + 1
}
