use crate::parse::{self, FILE_LINES};
use crate::text::{count, lossy};
use crate::{Repo, Result, args};
use protocol::{DiffKind, DiffLine, GitFile, GitHunk, GitState, GitStatus};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// The files one group lists, for a tree with a large folder nobody ignored.
const LIST_LIMIT: usize = 1000;
/// The largest untracked file read to show it.
const UNTRACKED_READ: u64 = 1 << 20;

/// A hunk, and the bytes git printed for it, header included, for applying it
/// on its own.
#[derive(Debug, Clone, Default)]
pub struct Hunk {
    pub shown: GitHunk,
    pub raw: Vec<u8>,
}

/// One path on one side of the index: staged, against HEAD, or unstaged,
/// against the index.
#[derive(Debug, Clone, Default)]
pub struct File {
    pub path: String,
    pub binary: bool,
    /// An untracked symbolic link, shown without reading what it points to.
    pub link: bool,
    pub added: i64,
    pub removed: i64,
    pub omitted: i64,
    pub hunks: Vec<Hunk>,
    /// The file header git printed before the hunks.
    pub head: Vec<u8>,
}

impl File {
    fn shown(self, state: GitState) -> GitFile {
        GitFile {
            path: self.path,
            state,
            binary: self.binary,
            link: self.link,
            added: self.added,
            removed: self.removed,
            omitted: self.omitted,
            hunks: Some(self.hunks.into_iter().map(|h| h.shown).collect()),
        }
    }
}

struct Entry {
    path: String,
    x: u8,
    y: u8,
}

impl Repo {
    /// Reads the branch, the index and the working tree.
    pub async fn status(&self, cancel: &CancellationToken) -> Result<GitStatus> {
        let fixed = [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--no-renames",
        ];
        let out = self.read(cancel, &args(&fixed, &self.scope())).await?;
        let (mut st, entries) = parse_status(&out);
        if let Ok(remotes) = self.read(cancel, &["remote"]).await {
            st.remotes = !remotes.trim_ascii().is_empty();
        }
        let mut staged = self.diff_files(cancel, true, &[]).await?;
        let mut unstaged = self.diff_files(cancel, false, &[]).await?;

        let repo = self.clone();
        let list = move || {
            for e in &entries {
                let Some(path) = repo.local(&e.path) else {
                    continue;
                };
                match e.x {
                    b'u' => {
                        let file = File {
                            path: path.into(),
                            ..Default::default()
                        };
                        add(&mut st.unstaged, &mut st.hidden, || {
                            file.shown(GitState::Conflict)
                        });
                    }
                    b'?' => add(&mut st.unstaged, &mut st.hidden, || {
                        repo.untracked(path).shown(GitState::Untracked)
                    }),
                    _ => {
                        if e.x != b'.' {
                            add(&mut st.staged, &mut st.hidden, || {
                                pick(&mut staged, path, e.x)
                            });
                        }
                        if e.y != b'.' {
                            add(&mut st.unstaged, &mut st.hidden, || {
                                pick(&mut unstaged, path, e.y)
                            });
                        }
                    }
                }
            }
            st
        };
        tokio::task::spawn_blocking(list)
            .await
            .map_err(|e| crate::Error::Other(e.to_string()))
    }

    /// Runs git diff for one side of the index and parses it by path.
    pub(crate) async fn diff_files(
        &self,
        cancel: &CancellationToken,
        staged: bool,
        paths: &[String],
    ) -> Result<HashMap<String, File>> {
        let out = self.diff(cancel, staged, paths).await?;
        Ok(parse::diff(&out)
            .into_iter()
            .map(|f| (f.path.clone(), f))
            .collect())
    }

    pub(crate) async fn diff(
        &self,
        cancel: &CancellationToken,
        staged: bool,
        paths: &[String],
    ) -> Result<Vec<u8>> {
        let mut all = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "-U3",
        ];
        if staged {
            all.push("--cached");
        }
        let relative = format!("--relative={}", self.prefix);
        if !self.prefix.is_empty() {
            all.push(&relative);
        }
        let paths = if paths.is_empty() {
            self.scope()
        } else {
            self.fulls(paths)
        };
        self.read(cancel, &args(&all, &paths)).await
    }

    /// Shows a file git does not know as wholly added.
    pub(crate) fn untracked(&self, path: &str) -> File {
        let mut f = File {
            path: path.to_string(),
            ..Default::default()
        };
        let Ok(abs) = self.inside(path) else {
            return f;
        };
        // A link is not followed: what it points to may be any file on the
        // machine, and its content would reach the panel and a draft.
        let Ok(info) = std::fs::symlink_metadata(&abs) else {
            return f;
        };
        if info.is_symlink() {
            f.link = true;
            return f;
        }
        if !info.is_file() || info.len() > UNTRACKED_READ {
            f.binary = info.is_file();
            return f;
        }
        let Ok(data) = std::fs::read(&abs) else {
            return f;
        };
        let text = match String::from_utf8(data) {
            Ok(text) if !text.contains('\0') => text,
            _ => {
                f.binary = true;
                return f;
            }
        };
        let mut lines: Vec<DiffLine> = Vec::new();
        for line in text.split_inclusive('\n') {
            f.added += 1;
            if lines.len() < FILE_LINES {
                let line = line.strip_suffix('\n').unwrap_or(line);
                let line = line.strip_suffix('\r').unwrap_or(line);
                lines.push(DiffLine {
                    kind: DiffKind::Added,
                    text: line.to_string(),
                });
            } else {
                f.omitted += 1;
            }
        }
        if !lines.is_empty() {
            let shown = GitHunk {
                new_start: 1,
                new_lines: f.added,
                lines,
                ..Default::default()
            };
            f.hunks.push(Hunk {
                shown,
                raw: Vec::new(),
            });
        }
        f
    }
}

fn add(list: &mut Vec<GitFile>, hidden: &mut i64, file: impl FnOnce() -> GitFile) {
    if list.len() < LIST_LIMIT {
        list.push(file());
    } else {
        *hidden += 1;
    }
}

/// Takes a path's diff and names its state from the status letter, which is
/// the account git keeps of the path rather than what its diff looks like.
fn pick(diffs: &mut HashMap<String, File>, path: &str, letter: u8) -> GitFile {
    let mut f = diffs.remove(path).unwrap_or_else(|| File {
        path: path.to_string(),
        ..Default::default()
    });
    parse::trim(&mut f);
    f.shown(match letter {
        b'A' => GitState::New,
        b'D' => GitState::Deleted,
        _ => GitState::Changed,
    })
}

/// Reads porcelain v2 with -z. Renames are off, so every entry is one path.
fn parse_status(out: &[u8]) -> (GitStatus, Vec<Entry>) {
    let mut st = GitStatus::default();
    let mut entries = Vec::new();
    for line in out.split(|b| *b == 0) {
        let line = lossy(line);
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            if oid != "(initial)" {
                st.head = oid.get(..7).unwrap_or_default().to_string();
            }
        } else if let Some(head) = line.strip_prefix("# branch.head ") {
            st.detached = head == "(detached)";
            if !st.detached {
                st.branch = head.to_string();
            }
        } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
            st.upstream = upstream.to_string();
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for f in ab.split_whitespace() {
                match f.strip_prefix('+') {
                    Some(ahead) => st.ahead = count(ahead),
                    None => st.behind = count(f.trim_start_matches('-')),
                }
            }
        } else if line.starts_with("1 ") {
            // 1 XY sub mH mI mW hH hI path
            let f: Vec<&str> = line.splitn(9, ' ').collect();
            if let ([_, xy, .., path], 9) = (f.as_slice(), f.len())
                && let [x, y] = *xy.as_bytes()
            {
                entries.push(Entry {
                    path: path.to_string(),
                    x,
                    y,
                });
            }
        } else if line.starts_with("u ") {
            // u XY sub m1 m2 m3 mW h1 h2 h3 path
            if let Some(path) = line.splitn(11, ' ').nth(10) {
                entries.push(Entry {
                    path: path.to_string(),
                    x: b'u',
                    y: b'u',
                });
            }
        } else if let Some(path) = line.strip_prefix("? ") {
            entries.push(Entry {
                path: path.to_string(),
                x: b'?',
                y: b'?',
            });
        }
    }
    (st, entries)
}
