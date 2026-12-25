//! Lifts formulas out of the source before the markdown runs. Each leaves a
//! slot of private use characters, which are stripped from the source first so
//! nothing in the text can forge one.

use crate::Formula;

pub const SLOT_OPEN: char = '\u{E000}';
pub const SLOT_CLOSE: char = '\u{E001}';

fn run(src: &[u8], at: usize, c: u8) -> usize {
    src[at..].iter().take_while(|&&b| b == c).count()
}

fn find(src: &str, from: usize, needle: &str) -> Option<usize> {
    src.get(from..)?.find(needle).map(|i| from + i)
}

/// Index just past the line that closes a fence, or the end of the source.
fn fence_end(src: &[u8], open: usize, c: u8, size: usize) -> usize {
    let next_line = |at: usize| {
        src[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| at + i + 1)
    };
    let Some(mut line) = next_line(open) else {
        return src.len();
    };
    while line < src.len() {
        let start = line + run(src, line, b' ');
        if run(src, start, c) >= size {
            return next_line(start).unwrap_or(src.len());
        }
        match next_line(line) {
            Some(n) => line = n,
            None => break,
        }
    }
    src.len()
}

/// Index of the dollar that closes inline math. The delimiters hug their
/// contents, the closer is not followed by a digit, and no backtick or blank
/// line falls between.
fn inline_math_end(src: &[u8], open: usize, limit: &mut usize) -> Option<usize> {
    if src.get(open + 1).is_none_or(u8::is_ascii_whitespace) {
        return None;
    }
    let mut i = open + 1;
    while i < src.len() && *limit > 0 {
        *limit -= 1;
        match src[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'`' => return None,
            b'\n' if src.get(i + 1) == Some(&b'\n') => return None,
            b'$' => {
                let ok = i != open + 1
                    && !src[i - 1].is_ascii_whitespace()
                    && !src.get(i + 1).is_some_and(u8::is_ascii_digit);
                return ok.then_some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn spans_fence(tex: &str) -> bool {
    tex.split('\n').any(|l| {
        let l = l.trim_start();
        l.starts_with("```") || l.starts_with("~~~")
    })
}

/// Replaces every closed formula with a slot. Code fences and code spans are
/// copied through untouched.
pub fn extract(source: &str) -> (String, Vec<Formula>) {
    let src: String = source
        .chars()
        .filter(|&c| c != SLOT_OPEN && c != SLOT_CLOSE)
        .collect();
    let b = src.as_bytes();
    let mut formulas: Vec<Formula> = Vec::new();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    // Bounds the total work of looking for closers in hostile input.
    let mut budget = src.len().saturating_mul(8).max(1 << 16);
    // Closers known to be absent from here on.
    let (mut no_paren, mut no_bracket, mut no_dollars) = (false, false, false);
    // Backtick run lengths that have no closer from here on.
    let mut unclosed = std::collections::HashSet::new();

    let slot = |formulas: &mut Vec<Formula>, out: &mut String, raw: &str, tex: &str, display| {
        out.push(SLOT_OPEN);
        out.push_str(&formulas.len().to_string());
        out.push(SLOT_CLOSE);
        formulas.push(Formula {
            raw: raw.into(),
            tex: tex.into(),
            display,
        });
    };

    while i < b.len() {
        let c = b[i];
        let line_start = i == 0 || b[i - 1] == b'\n';
        if line_start && (c == b'`' || c == b'~') {
            let size = run(b, i, c);
            if size >= 3 {
                let end = fence_end(b, i, c, size);
                out.push_str(&src[i..end]);
                i = end;
                continue;
            }
        }
        if c == b'`' {
            let size = run(b, i, b'`');
            let mut end = None;
            if !unclosed.contains(&size) {
                let mut j = i + size;
                while j < b.len() {
                    if b[j] == b'`' {
                        let n = run(b, j, b'`');
                        if n == size {
                            end = Some(j + n);
                            break;
                        }
                        j += n;
                    } else {
                        j += 1;
                    }
                }
                if end.is_none() {
                    unclosed.insert(size);
                }
            }
            let end = end.unwrap_or(i + size);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == b'\\' {
            let next = b.get(i + 1).copied();
            if let Some(n @ (b'(' | b'[')) = next {
                let display = n == b'[';
                let (close, absent) = if display {
                    ("\\]", &mut no_bracket)
                } else {
                    ("\\)", &mut no_paren)
                };
                let end = if *absent {
                    None
                } else {
                    find(&src, i + 2, close)
                };
                match end {
                    Some(end) if !(display && spans_fence(&src[i + 2..end])) => {
                        slot(
                            &mut formulas,
                            &mut out,
                            &src[i..end + 2],
                            &src[i + 2..end],
                            display,
                        );
                        i = end + 2;
                        continue;
                    }
                    Some(_) => {}
                    None => *absent = true,
                }
            }
            let len = 1 + src[i + 1..].chars().next().map_or(0, char::len_utf8);
            out.push_str(&src[i..i + len]);
            i += len;
            continue;
        }
        if c == b'$' {
            let size = run(b, i, b'$');
            if size >= 2 {
                let end = if no_dollars {
                    None
                } else {
                    find(&src, i + 2, "$$")
                };
                no_dollars |= end.is_none();
                match end {
                    Some(end) if !spans_fence(&src[i + 2..end]) => {
                        slot(
                            &mut formulas,
                            &mut out,
                            &src[i..end + 2],
                            &src[i + 2..end],
                            true,
                        );
                        i = end + 2;
                    }
                    _ => {
                        out.push_str(&src[i..i + size]);
                        i += size;
                    }
                }
                continue;
            }
            if let Some(end) = inline_math_end(b, i, &mut budget) {
                slot(
                    &mut formulas,
                    &mut out,
                    &src[i..end + 1],
                    &src[i + 1..end],
                    false,
                );
                i = end + 1;
                continue;
            }
        }
        let len = src[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&src[i..i + len]);
        i += len;
    }
    (out, formulas)
}
