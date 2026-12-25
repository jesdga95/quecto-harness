//! Text that may hold bytes that are not UTF-8. A bad byte counts as one
//! character, and is written as the escape for U+FFFD once it becomes JSON.

use std::io::{self, Read};
use std::ops::Range;

/// The first character and its width. A bad byte is None, one byte wide.
pub fn first(b: &[u8]) -> (Option<char>, usize) {
    let width = match b.first() {
        None => return (None, 0),
        Some(0..0x80) => 1,
        Some(0xc2..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf4) => 4,
        Some(_) => return (None, 1),
    };
    let text = b.get(..width).and_then(|c| std::str::from_utf8(c).ok());
    match text.and_then(|t| t.chars().next()) {
        Some(c) => (Some(c), width),
        None => (None, 1),
    }
}

/// The last character and its width.
fn last(b: &[u8]) -> (Option<char>, usize) {
    for width in 1..=b.len().min(4) {
        let at = b.len() - width;
        if starts_char(b[at]) {
            let (c, n) = first(&b[at..]);
            return if n == width { (c, n) } else { (None, 1) };
        }
    }
    (None, b.len().min(1))
}

/// Whether a byte is the first of a character rather than one inside it.
pub fn starts_char(b: u8) -> bool {
    b & 0xc0 != 0x80
}

pub fn lossy(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    for chunk in b.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| gojson::BAD_BYTE));
    }
    out
}

pub fn into_text(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| lossy(e.as_bytes()))
}

/// Whether the start of a file is not text. A NUL byte settles it; otherwise
/// bad bytes over one percent of it do.
pub fn looks_binary(sniff: &[u8]) -> bool {
    if sniff.contains(&0) {
        return true;
    }
    // The end may cut a character, which does not count against it.
    let mut end = sniff.len();
    for _ in 0..3 {
        if end == 0 || last(&sniff[..end]).0.is_some() {
            break;
        }
        end -= 1;
    }
    let mut bad = 0;
    let mut rest = &sniff[..end];
    while !rest.is_empty() {
        let (c, n) = first(rest);
        bad += usize::from(c.is_none());
        rest = &rest[n..];
    }
    bad > 0 && (sniff.len() < 100 || bad > sniff.len() / 100)
}

const BUFFER: usize = 64 << 10;

/// Reads lines through one fixed buffer, so a line longer than it arrives in
/// pieces rather than in memory at once.
pub struct Lines<R> {
    from: R,
    buf: Box<[u8]>,
    /// The part of the buffer read and not yet handed out.
    held: Range<usize>,
    ended: bool,
    scratch: Vec<u8>,
}

/// One line as far as it is kept, and how many bytes were left out.
pub struct Line<'a> {
    pub text: &'a [u8],
    pub over: usize,
}

impl<R: Read> Lines<R> {
    pub fn new(from: R) -> Self {
        Lines {
            from,
            buf: vec![0; BUFFER].into(),
            held: 0..0,
            ended: false,
            scratch: Vec::new(),
        }
    }

    /// Fills the buffer until it holds `want` bytes or the input ends.
    fn fill(&mut self, want: usize) -> io::Result<()> {
        if self.buf.len() - self.held.start < want {
            self.buf.copy_within(self.held.clone(), 0);
            self.held = 0..self.held.len();
        }
        while !self.ended && self.held.len() < want {
            match self.from.read(&mut self.buf[self.held.end..]) {
                Ok(0) => self.ended = true,
                Ok(n) => self.held.end += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// The start of the input, without consuming it.
    pub fn peek(&mut self, n: usize) -> io::Result<&[u8]> {
        self.fill(n)?;
        let held = &self.buf[self.held.clone()];
        Ok(&held[..held.len().min(n)])
    }

    /// The next piece of the input, up to and with a newline, a full buffer or
    /// the end. `whole` is false when the buffer filled first.
    fn piece(&mut self) -> io::Result<(Range<usize>, bool)> {
        let mut searched = 0;
        loop {
            let held = &self.buf[self.held.clone()];
            if let Some(i) = memchr::memchr(b'\n', &held[searched..]) {
                let end = self.held.start + searched + i + 1;
                let piece = self.held.start..end;
                self.held.start = end;
                return Ok((piece, true));
            }
            if self.ended || held.len() == BUFFER {
                let piece = self.held.clone();
                self.held.start = self.held.end;
                return Ok((piece, self.ended));
            }
            searched = held.len();
            self.fill(searched + 1)?;
        }
    }

    /// The next line without its ending, keeping at most `clip` bytes. None at
    /// the end of the input.
    pub fn next(&mut self, clip: usize) -> io::Result<Option<Line<'_>>> {
        self.scratch.clear();
        let (mut over, mut long) = (0, false);
        let piece = loop {
            let (mut piece, whole) = self.piece()?;
            if whole && piece.is_empty() && !long {
                return Ok(None);
            }
            if self.buf[piece.clone()].ends_with(b"\n") {
                piece.end -= 1;
                if self.buf[piece.clone()].ends_with(b"\r") {
                    piece.end -= 1;
                }
            }
            if whole && !long && piece.len() <= clip {
                break Some(piece);
            }
            let piece = &self.buf[piece];
            let kept = piece.len().min(clip.saturating_sub(self.scratch.len()));
            self.scratch.extend_from_slice(&piece[..kept]);
            over += piece.len() - kept;
            if whole {
                break None;
            }
            long = true;
        };
        let text = match piece {
            Some(piece) => &self.buf[piece],
            None => &self.scratch,
        };
        Ok(Some(Line { text, over }))
    }
}
