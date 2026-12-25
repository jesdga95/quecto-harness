use crate::status::{File, Hunk};
use crate::text::{lossy, number};
use protocol::{DiffKind, DiffLine, GitHunk};

/// The diff lines carried for one file.
pub const FILE_LINES: usize = 600;

#[derive(Default)]
struct Reader {
    files: Vec<File>,
    file: Option<File>,
    hunk: Option<Hunk>,
    skip: bool,
}

impl Reader {
    fn end_hunk(&mut self) {
        if let (Some(file), Some(hunk)) = (self.file.as_mut(), self.hunk.take()) {
            file.hunks.push(hunk);
        }
    }

    fn end_file(&mut self) {
        self.end_hunk();
        self.files.extend(self.file.take());
    }

    /// Takes one line with its ending.
    fn line(&mut self, whole: &[u8]) {
        let line = whole.strip_suffix(b"\n").unwrap_or(whole);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(paths) = line.strip_prefix(b"diff --git ") {
            self.end_file();
            self.skip = false;
            let mut file = File {
                path: lossy(&git_path(paths)),
                ..Default::default()
            };
            keep(&mut file.head, whole);
            self.file = Some(file);
            return;
        }
        if line.starts_with(b"diff --cc ") || line.starts_with(b"diff --combined ") {
            self.end_file();
            self.skip = true;
            return;
        }
        let Some(file) = self.file.as_mut().filter(|_| !self.skip) else {
            return;
        };
        if line.starts_with(b"@@ ") {
            self.end_hunk();
            self.hunk = hunk_header(line).map(|shown| Hunk {
                shown,
                raw: Vec::new(),
            });
            if let Some(hunk) = self.hunk.as_mut() {
                keep(&mut hunk.raw, whole);
            }
            return;
        }
        let Some(hunk) = self.hunk.as_mut() else {
            if let Some(path) = line.strip_prefix(b"+++ ") {
                if path != b"/dev/null" {
                    file.path = lossy(strip(&unquote(path)));
                }
            } else if line.starts_with(b"Binary files ") || line == b"GIT binary patch" {
                file.binary = true;
            }
            keep(&mut file.head, whole);
            return;
        };
        keep(&mut hunk.raw, whole);
        let kind = match line.first() {
            // A blank context line loses its leading space in some pipelines.
            None | Some(b' ') => DiffKind::Context,
            Some(b'+') => DiffKind::Added,
            Some(b'-') => DiffKind::Removed,
            Some(_) => return,
        };
        file.added += i64::from(kind == DiffKind::Added);
        file.removed += i64::from(kind == DiffKind::Removed);
        let text = lossy(line.get(1..).unwrap_or_default());
        hunk.shown.lines.push(DiffLine { kind, text });
    }
}

/// Adds a line as git printed it, its carriage return included, so a patch cut
/// from a file with CRLF endings still applies.
fn keep(to: &mut Vec<u8>, whole: &[u8]) {
    to.extend_from_slice(whole);
    if !whole.ends_with(b"\n") {
        to.push(b'\n');
    }
}

/// Reads the output of git diff into files with every hunk whole. Combined
/// diffs, which git prints for a path in conflict, are skipped: the path is
/// listed from the status instead.
pub fn diff(out: &[u8]) -> Vec<File> {
    let mut reader = Reader::default();
    for line in out.split_inclusive(|b| *b == b'\n') {
        reader.line(line);
    }
    reader.end_file();
    reader.files
}

/// Reads "@@ -a,b +c,d @@ section". A count left out is one.
fn hunk_header(line: &[u8]) -> Option<GitHunk> {
    let line = lossy(line);
    let (ranges, section) = line.strip_prefix("@@ ")?.split_once(" @@")?;
    let mut ranges = ranges.split_whitespace();
    let (old, new) = (ranges.next()?, ranges.next()?);
    if ranges.next().is_some() {
        return None;
    }
    let (old_start, old_lines) = range(old.strip_prefix('-')?)?;
    let (new_start, new_lines) = range(new.strip_prefix('+')?)?;
    Some(GitHunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        section: section.trim().to_string(),
        lines: Vec::new(),
    })
}

fn range(s: &str) -> Option<(i64, i64)> {
    match s.split_once(',') {
        Some((start, count)) => Some((number(start.as_bytes())?, number(count.as_bytes())?)),
        None => Some((number(s.as_bytes())?, 1)),
    }
}

/// Takes the path out of "a/x b/x". Renames are off, so both halves name the
/// same path and the line splits in the middle.
fn git_path(s: &[u8]) -> Vec<u8> {
    if s.starts_with(b"\"")
        && let Some(i) = s.windows(2).position(|w| w == b"\" ")
        && i > 0
    {
        return strip(&unquote(&s[..=i])).to_vec();
    }
    if s.len() >= 5 && s.len() % 2 == 1 {
        let half = (s.len() - 5) / 2;
        if s.starts_with(b"a/") && s[2 + half..].starts_with(b" b/") {
            return s[2..2 + half].to_vec();
        }
    }
    strip(s).to_vec()
}

/// Reads a path git wrote in C-style quotes because it holds a character a
/// line cannot.
fn unquote(s: &[u8]) -> Vec<u8> {
    if s.len() < 2 || s[0] != b'"' {
        return s.to_vec();
    }
    unescape(s).unwrap_or_else(|| {
        let from = s.iter().position(|b| *b != b'"').unwrap_or(s.len());
        let to = s.iter().rposition(|b| *b != b'"').map_or(from, |i| i + 1);
        s[from..to].to_vec()
    })
}

fn unescape(s: &[u8]) -> Option<Vec<u8>> {
    let mut rest = s.strip_prefix(b"\"")?.strip_suffix(b"\"")?.iter().copied();
    let mut out = Vec::new();
    while let Some(b) = rest.next() {
        out.push(match b {
            b'"' => return None,
            b'\\' => match rest.next()? {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                c @ (b'"' | b'\\') => c,
                c @ b'0'..=b'7' => {
                    let mut n = u32::from(c - b'0');
                    for _ in 0..2 {
                        n = n * 8
                            + u32::from(rest.next().filter(|d| (b'0'..=b'7').contains(d))? - b'0');
                    }
                    u8::try_from(n).ok()?
                }
                _ => return None,
            },
            b => b,
        });
    }
    Some(out)
}

fn strip(p: &[u8]) -> &[u8] {
    match p {
        [b'a' | b'b', b'/', rest @ ..] => rest,
        _ => p,
    }
}

/// Cuts a file's hunks to the line budget for display. The counts stay true
/// and omitted says how many lines were left off.
pub fn trim(f: &mut File) {
    let mut budget = FILE_LINES;
    f.hunks.retain_mut(|h| {
        let lines = &mut h.shown.lines;
        let kept = lines.len().min(budget);
        f.omitted += (lines.len() - kept) as i64;
        lines.truncate(kept);
        let keep = budget > 0;
        budget -= kept;
        keep
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_edges() {
        let out = b"diff --git a/has space.txt b/has space.txt
index 1111111..2222222 100644
--- a/has space.txt
+++ b/has space.txt
@@ -1 +1 @@ func top() {
-old
\\ No newline at end of file
+new
\\ No newline at end of file
diff --git a/img.png b/img.png
index 3333333..4444444 100644
Binary files a/img.png and b/img.png differ
diff --cc conflicted.txt
index 5555555,6666666..0000000
--- a/conflicted.txt
+++ b/conflicted.txt
@@@ -1,1 -1,1 +1,5 @@@
++<<<<<<< ours
diff --git \"a/tab\\there.txt\" \"b/tab\\there.txt\"
new file mode 100644
--- /dev/null
+++ \"b/tab\\there.txt\"
@@ -0,0 +1,2 @@
+a
+b
";
        let files = diff(out);
        assert_eq!(files.len(), 3);
        let f = &files[0];
        assert_eq!(
            (f.path.as_str(), f.added, f.removed, f.hunks.len()),
            ("has space.txt", 1, 1, 1)
        );
        let h = &f.hunks[0];
        assert_eq!(
            (h.shown.old_start, h.shown.old_lines, h.shown.new_lines),
            (1, 1, 1)
        );
        assert_eq!(
            (h.shown.section.as_str(), h.shown.lines.len()),
            ("func top() {", 2)
        );
        // Without the marker, applying the hunk would add a newline.
        assert!(lossy(&h.raw).contains("\\ No newline at end of file"));
        assert!(files[1].binary && files[1].path == "img.png");
        assert_eq!(
            (files[2].path.as_str(), files[2].added),
            ("tab\there.txt", 2)
        );
        assert_eq!(files[2].hunks[0].shown.old_start, 0);
    }

    #[test]
    fn trim_keeps_counts() {
        let line = DiffLine {
            kind: DiffKind::Added,
            text: "x".into(),
        };
        let shown = GitHunk {
            lines: vec![line; 100],
            ..Default::default()
        };
        let hunk = Hunk {
            shown,
            raw: Vec::new(),
        };
        let mut f = File {
            added: 700,
            hunks: vec![hunk; 7],
            ..Default::default()
        };
        trim(&mut f);
        let carried: usize = f.hunks.iter().map(|h| h.shown.lines.len()).sum();
        assert_eq!(
            (carried, f.hunks.len(), f.omitted, f.added),
            (600, 6, 100, 700)
        );
    }

    #[test]
    fn quoted_paths() {
        assert_eq!(
            unquote(b"\"b/\\303\\251\\\\\\\"\\001\""),
            "b/é\\\"\u{1}".as_bytes()
        );
        assert_eq!(unquote(b"\"b/\\q\""), b"b/\\q");
        assert_eq!(unquote(b"plain"), b"plain");
        assert_eq!(git_path(b"a/x b/x b/x b/x"), b"x b/x");
    }

    #[test]
    fn invalid_text_never_panics() {
        let files = diff(b"diff --git a/\xff b/\xff\n--- a\n+++ \"\n@@ -1 +1 @@ \xe9\n+\xe9\xe9\n@@ bad\nx\n@@ @@\n");
        assert_eq!(files[0].hunks[0].shown.lines[0].text, "\u{fffd}\u{fffd}");
    }
}
