//! File name patterns, matched as Go's filepath.Match matches them.

use crate::bytes::first;

/// The pattern cannot be read.
#[derive(Debug, PartialEq, Eq)]
pub struct BadPattern;

/// Whether a pattern matches all of a name. The pattern is read only as far as
/// the match goes.
pub fn matches(pattern: &str, name: &str) -> Result<bool, BadPattern> {
    let (mut pattern, mut name) = (pattern.as_bytes(), name.as_bytes());
    'pattern: while !pattern.is_empty() {
        let (star, chunk, rest) = split(pattern);
        pattern = rest;
        if star && chunk.is_empty() {
            return Ok(!name.contains(&b'/'));
        }
        let fits = |left: &[u8]| left.is_empty() || !rest.is_empty();
        if let Some(left) = piece(chunk, name)?
            && fits(left)
        {
            name = left;
            continue;
        }
        if star {
            for i in 0..name.len() {
                if name[i] == b'/' {
                    break;
                }
                if let Some(left) = piece(chunk, &name[i + 1..])?
                    && fits(left)
                {
                    name = left;
                    continue 'pattern;
                }
            }
        }
        return Ok(false);
    }
    Ok(name.is_empty())
}

/// The next run of the pattern without a star, whether one stood before it,
/// and what follows.
fn split(pattern: &[u8]) -> (bool, &[u8], &[u8]) {
    let stars = pattern.iter().take_while(|b| **b == b'*').count();
    let pattern = &pattern[stars..];
    let (mut i, mut in_class) = (0, false);
    while i < pattern.len() {
        match pattern[i] {
            b'\\' => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'*' if !in_class => break,
            _ => {}
        }
        i += 1;
    }
    let (chunk, rest) = pattern.split_at(i.min(pattern.len()));
    (stars > 0, chunk, rest)
}

/// What is left of the text after a chunk matched its start. The chunk is read
/// to its end even once it cannot match, so a bad one is reported.
fn piece<'a>(mut chunk: &[u8], mut text: &'a [u8]) -> Result<Option<&'a [u8]>, BadPattern> {
    let mut failed = false;
    while let Some(&c) = chunk.first() {
        failed = failed || text.is_empty();
        match c {
            b'[' => {
                let mut wanted = 0;
                if !failed {
                    let (c, n) = first(text);
                    wanted = c.map_or(0xfffd, u32::from);
                    text = &text[n..];
                }
                chunk = &chunk[1..];
                let negated = chunk.first() == Some(&b'^');
                if negated {
                    chunk = &chunk[1..];
                }
                let (mut found, mut any) = (false, false);
                while !(any && chunk.first() == Some(&b']')) {
                    let low = class_char(&mut chunk)?;
                    let mut high = low;
                    if chunk.first() == Some(&b'-') {
                        chunk = &chunk[1..];
                        high = class_char(&mut chunk)?;
                    }
                    found = found || (low..=high).contains(&wanted);
                    any = true;
                }
                chunk = &chunk[1..];
                failed = failed || found == negated;
            }
            b'?' => {
                if !failed {
                    failed = text[0] == b'/';
                    text = &text[first(text).1..];
                }
                chunk = &chunk[1..];
            }
            _ => {
                if c == b'\\' {
                    chunk = &chunk[1..];
                }
                let want = *chunk.first().ok_or(BadPattern)?;
                if !failed {
                    failed = want != text[0];
                    text = &text[1..];
                }
                chunk = &chunk[1..];
            }
        }
    }
    Ok((!failed).then_some(text))
}

/// One character of a class, which may be escaped and is never its end.
fn class_char(chunk: &mut &[u8]) -> Result<u32, BadPattern> {
    if matches!(chunk.first(), None | Some(b'-' | b']')) {
        return Err(BadPattern);
    }
    if chunk[0] == b'\\' {
        *chunk = &chunk[1..];
    }
    let (c, n) = first(chunk);
    let c = c.ok_or(BadPattern)?;
    *chunk = &chunk[n..];
    if chunk.is_empty() {
        Err(BadPattern)
    } else {
        Ok(u32::from(c))
    }
}
