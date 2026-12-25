//! read: numbered lines of a text file.

use crate::args::decode;
use crate::bytes::{Lines, into_text, looks_binary};
use crate::find::SNIFF;
use crate::{Outcome, Runner};
use gostd::op_error;
use std::fs::{self, File};
use std::io::Write;

pub(crate) const MAX_READABLE: u64 = 64 << 20;

/// How much of one line a read shows. A minified file is one line, and this
/// leaves room in the page for the lines after it.
const LINE_CLIP: usize = 2000;

args! {
    pub struct ReadFileArgs("tools.ReadFileArgs") {
        pub path: String => "path",
        pub offset: Option<i64> => "offset",
        pub limit: Option<i64> => "limit",
    }
}

impl Runner {
    pub fn read_file(&self, raw: &str) -> Result<Outcome, String> {
        let ReadFileArgs {
            path: arg,
            offset,
            limit,
        } = decode("read", raw)?;
        if arg.is_empty() {
            return Err("read needs a path".to_owned());
        }
        let path = self.resolve_read(&arg)?;
        let info = fs::metadata(&path).map_err(|_| format!("{arg}: no such file"))?;
        if info.is_dir() {
            return Err(format!("{arg} is a directory"));
        }
        if info.len() > MAX_READABLE {
            return Err(format!(
                "{arg} is {} MB, too large to read: use bash with sed -n to take a range of lines",
                info.len() >> 20
            ));
        }
        if info.len() == 0 {
            self.note_seen(&path, &info);
            return Ok(Outcome::text(format!("{arg} is empty")));
        }

        let file = File::open(&path)
            .map_err(|_| format!("open {arg}: check the permissions on the file"))?;
        let failed = |e| format!("read {arg}: {}", op_error("read", &path, &e));
        let mut lines = Lines::new(file);
        if looks_binary(lines.peek(SNIFF).map_err(failed)?) {
            return Err(format!("{arg} looks like a binary file, not read"));
        }

        let offset = offset.filter(|n| *n > 0).unwrap_or(1);
        let limit = limit.filter(|n| *n > 0).unwrap_or(self.read_lines);
        let clip = self.read_limit.min(LINE_CLIP);

        let mut out: Vec<u8> = Vec::new();
        let (mut number, mut emitted) = (0i64, 0i64);
        let mut full = false;
        while emitted < limit {
            let Some(line) = lines.next(clip).map_err(failed)? else {
                break;
            };
            number += 1;
            if number < offset {
                continue;
            }
            if out.len() >= self.read_limit {
                full = true;
                break;
            }
            let _ = write!(out, "{number:>6}\t");
            out.extend_from_slice(line.text);
            if line.over > 0 {
                let _ = write!(out, " ... {} more bytes on this line", line.over);
            }
            out.push(b'\n');
            emitted += 1;
        }

        let mut truncated = full;
        if full {
            let kb = self.read_limit / 1024;
            let _ = writeln!(out, "... stopped at {kb} KB, use offset {number}");
        } else {
            let mut remaining = 0;
            let next = number + 1;
            loop {
                match lines.next(0) {
                    Ok(Some(_)) => remaining += 1,
                    Ok(None) => break,
                    // A failed count must not read as the end of the file.
                    Err(_) => {
                        remaining = -1;
                        break;
                    }
                }
            }
            truncated = truncated || remaining != 0;
            let _ = match remaining {
                0 => Ok(()),
                -1 => writeln!(out, "... more lines follow, use offset {next}"),
                n => writeln!(out, "... {n} more lines, use offset {next}"),
            };
        }
        if emitted == 0 && !full {
            return Ok(Outcome::text(format!(
                "{arg} has no line {offset}, the file has {number} lines"
            )));
        }
        self.note_seen(&path, &info);
        Ok(Outcome {
            bytes: out.len(),
            output: into_text(out),
            truncated,
            ..Outcome::default()
        })
    }
}
