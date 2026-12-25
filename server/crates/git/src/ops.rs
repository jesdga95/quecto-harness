use crate::text::{count, lossy};
use crate::{Error, Repo, Result, args, other};
use gostd::errno;
use protocol::{GitBranch, GitBranches, GitCommit, GitCommitFile, GitHunkRef, GitState};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use tokio_util::sync::CancellationToken;

/// What to do with one hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
    Discard,
}

impl std::str::FromStr for HunkAction {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "stage" => Ok(HunkAction::Stage),
            "unstage" => Ok(HunkAction::Unstage),
            "discard" => Ok(HunkAction::Discard),
            _ => other(format!("unknown hunk action {}", gostd::quote(s))),
        }
    }
}

/// What the commit box sends.
#[derive(Debug, Clone, Default)]
pub struct Commit {
    pub message: String,
    pub amend: bool,
    /// Stages every change in the project first, for a commit made with
    /// nothing staged.
    pub all: bool,
}

/// A branch switch.
#[derive(Debug, Clone, Default)]
pub struct Checkout {
    pub branch: String,
    /// Makes the branch, from start when given.
    pub create: bool,
    pub start: String,
    /// Puts uncommitted changes away first rather than carrying them.
    pub stash: bool,
}

impl Repo {
    /// Adds paths to the index, deletions included.
    pub async fn stage(&self, cancel: &CancellationToken, paths: &[String]) -> Result<()> {
        if !paths.is_empty() {
            self.write(cancel, None, &args(&["add", "-A"], &self.fulls(paths)))
                .await?;
        }
        Ok(())
    }

    /// Takes paths out of the index and leaves the working tree alone. A
    /// branch with no commits has no HEAD to reset to, so the paths are
    /// removed from the index instead.
    pub async fn unstage(&self, cancel: &CancellationToken, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let fixed: &[&str] = if self.has_head(cancel).await {
            &["reset", "-q", "HEAD"]
        } else {
            &["rm", "--cached", "-r", "-q", "--ignore-unmatch"]
        };
        self.write(cancel, None, &args(fixed, &self.fulls(paths)))
            .await?;
        Ok(())
    }

    /// Puts unstaged changes back to the index. A path git does not track is
    /// deleted, since there is nothing to put it back to.
    pub async fn discard(&self, cancel: &CancellationToken, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let untracked = self.untracked_set(cancel, paths).await?;
        let mut tracked = Vec::new();
        for p in paths {
            if !untracked.contains(p) {
                tracked.push(p.clone());
                continue;
            }
            let abs = self.inside(p)?;
            let removed = std::fs::remove_file(&abs).or_else(|e| match std::fs::remove_dir(&abs) {
                Err(d) if d.kind() != std::io::ErrorKind::NotADirectory => Err(d),
                Err(_) => Err(e),
                Ok(()) => Ok(()),
            });
            match removed {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return other(format!(
                        "delete {p}: remove {}: {}",
                        abs.display(),
                        errno(&e)
                    ));
                }
                _ => {}
            }
        }
        if !tracked.is_empty() {
            self.write(
                cancel,
                None,
                &args(&["checkout", "-q"], &self.fulls(&tracked)),
            )
            .await?;
        }
        Ok(())
    }

    async fn untracked_set(
        &self,
        cancel: &CancellationToken,
        paths: &[String],
    ) -> Result<HashSet<String>> {
        let found = self.others(cancel, &self.fulls(paths)).await?;
        Ok(found.into_iter().collect())
    }

    /// The untracked files a pathspec names, as project paths.
    async fn others(&self, cancel: &CancellationToken, spec: &[String]) -> Result<Vec<String>> {
        let fixed = ["ls-files", "-z", "--others", "--exclude-standard"];
        let out = lossy(&self.read(cancel, &args(&fixed, spec)).await?);
        let paths = out.split('\0').filter(|p| !p.is_empty());
        Ok(paths
            .filter_map(|p| self.local(p))
            .map(str::to_string)
            .collect())
    }

    /// Stages, unstages or discards one hunk, named by git's own header
    /// numbers, so one that moved since it was shown is not applied. A file
    /// git does not track has no hunk to cut, so the whole file is taken.
    pub async fn apply_hunk(
        &self,
        cancel: &CancellationToken,
        hunk: &GitHunkRef,
        action: HunkAction,
    ) -> Result<()> {
        let path = [hunk.path.clone()];
        if !hunk.staged
            && self
                .untracked_set(cancel, &path)
                .await?
                .contains(&hunk.path)
        {
            return match action {
                HunkAction::Discard => self.discard(cancel, &path).await,
                _ => self.stage(cancel, &path).await,
            };
        }
        let files = self.diff_files(cancel, hunk.staged, &path).await?;
        let file = files.get(&hunk.path).ok_or(Error::HunkMoved)?;
        let found = file.hunks.iter().find(|h| {
            let h = &h.shown;
            (h.old_start, h.old_lines, h.new_start, h.new_lines)
                == (
                    hunk.old_start,
                    hunk.old_lines,
                    hunk.new_start,
                    hunk.new_lines,
                )
        });
        let patch = [file.head.as_slice(), &found.ok_or(Error::HunkMoved)?.raw].concat();
        let mut all = vec!["apply", "--whitespace=nowarn"];
        let directory = format!("--directory={}", self.prefix.trim_end_matches('/'));
        if !self.prefix.is_empty() {
            all.push(&directory);
        }
        all.extend_from_slice(match action {
            HunkAction::Stage => &["--cached"],
            HunkAction::Unstage => &["--cached", "--reverse"],
            HunkAction::Discard => &["--reverse"],
        });
        all.push("-");
        self.write(cancel, Some(&patch), &all).await?;
        Ok(())
    }

    /// Records the index, and answers with the new commit's short hash.
    pub async fn commit(&self, cancel: &CancellationToken, req: &Commit) -> Result<String> {
        if req.all {
            let mut scope = self.scope();
            if scope.is_empty() {
                scope = vec!["--".into(), ".".into()];
            }
            self.write(cancel, None, &args(&["add", "-A"], &scope))
                .await?;
        }
        let mut all = vec!["commit", "-q"];
        if req.amend {
            all.push("--amend");
        }
        let mut stdin = None;
        if !req.message.trim().is_empty() {
            all.extend(["-F", "-"]);
            stdin = Some(req.message.as_bytes());
        } else if req.amend {
            all.push("--no-edit");
        } else {
            return other("a commit needs a message");
        }
        self.write(cancel, stdin, &all).await?;
        let out = self.read(cancel, &["rev-parse", "--short", "HEAD"]).await?;
        Ok(lossy(&out).trim().to_string())
    }

    /// Moves the branch back one commit and keeps that commit's changes
    /// staged. The first commit on a branch has no parent, so the branch is
    /// emptied instead.
    pub async fn undo(&self, cancel: &CancellationToken) -> Result<()> {
        let fixed: &[&str] = if self.verify(cancel, "HEAD~1").await {
            &["reset", "--soft", "-q", "HEAD~1"]
        } else {
            &["update-ref", "-d", "HEAD"]
        };
        self.write(cancel, None, fixed).await?;
        Ok(())
    }

    async fn verify(&self, cancel: &CancellationToken, name: &str) -> bool {
        self.read(cancel, &["rev-parse", "--verify", "-q", name])
            .await
            .is_ok()
    }

    pub(crate) async fn has_head(&self, cancel: &CancellationToken) -> bool {
        self.verify(cancel, "HEAD").await
    }

    /// Reads every remote.
    pub async fn fetch(&self, cancel: &CancellationToken) -> Result<()> {
        self.remote(cancel, &["fetch", "--all", "--prune", "-q"])
            .await?;
        Ok(())
    }

    /// Brings the upstream in when it fast forwards. A pull that would merge
    /// is left for the user, since a merge needs decisions this cannot make.
    pub async fn pull(&self, cancel: &CancellationToken) -> Result<()> {
        self.remote(cancel, &["pull", "--ff-only", "-q"]).await?;
        Ok(())
    }

    /// Sends the branch to its upstream, or to the one remote with an upstream
    /// set when the branch has none yet.
    pub async fn push(&self, cancel: &CancellationToken) -> Result<()> {
        let upstream = ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"];
        if self.read(cancel, &upstream).await.is_ok() {
            self.remote(cancel, &["push", "-q"]).await?;
            return Ok(());
        }
        let out = lossy(&self.read(cancel, &["remote"]).await?);
        let remotes: Vec<&str> = out.split_whitespace().collect();
        let name = match remotes.as_slice() {
            all if all.contains(&"origin") => "origin",
            [only] => only,
            [] => return other("this repository has no remote to push to"),
            _ => {
                return other(
                    "this branch has no upstream and there is more than one remote to choose from",
                );
            }
        };
        self.remote(cancel, &["push", "-q", "-u", name, "HEAD"])
            .await?;
        Ok(())
    }

    /// Puts every change, untracked files included, on the stash.
    pub async fn stash(&self, cancel: &CancellationToken, message: &str) -> Result<()> {
        let mut all = vec!["stash", "push", "-q", "--include-untracked"];
        if !message.is_empty() {
            all.extend(["-m", message]);
        }
        self.write(cancel, None, &all).await?;
        Ok(())
    }

    /// Switches branch. A remote branch with no local one of that name is
    /// checked out as a new local branch tracking it.
    pub async fn checkout(&self, cancel: &CancellationToken, req: &Checkout) -> Result<()> {
        let name = req.branch.trim();
        if name.is_empty() {
            return other("a branch needs a name");
        }
        if req.stash {
            self.stash(cancel, &format!("Before switching to {name}"))
                .await?;
        }
        let mut switch = vec!["switch", "-q"];
        if req.create {
            if self
                .read(cancel, &["check-ref-format", "--branch", name])
                .await
                .is_err()
            {
                return other(format!("{} is not a valid branch name", gostd::quote(name)));
            }
            switch.extend(["-c", name]);
            if !req.start.is_empty() {
                switch.push(&req.start);
            }
        } else if self.verify(cancel, &format!("refs/heads/{name}")).await {
            switch.push(name);
        } else if self.verify(cancel, &format!("refs/remotes/{name}")).await {
            let local = name.split_once('/').map_or("", |(_, local)| local);
            if self.verify(cancel, &format!("refs/heads/{local}")).await {
                switch.push(local);
            } else {
                switch.extend(["--track", name]);
            }
        } else {
            return other(format!("there is no branch named {name}"));
        }
        self.write(cancel, None, &switch).await?;
        Ok(())
    }

    /// Lists local branches and remote branches, most recently committed first.
    pub async fn branches(&self, cancel: &CancellationToken) -> Result<GitBranches> {
        const LOCAL: &str =
            "--format=%(refname:short)%00%(HEAD)%00%(upstream:short)%00%(upstream:track,nobracket)";
        const REMOTE: &str = "--format=%(refname:short)%00%(symref)";
        let list = ["for-each-ref", "--sort=-committerdate"];
        let out = self
            .read(cancel, &[&list[..], &[LOCAL, "refs/heads"]].concat())
            .await?;
        let mut local = Vec::new();
        for line in lossy(&out).split('\n') {
            let f: Vec<&str> = line.split('\0').collect();
            let [name, head, upstream, track, ..] = f.as_slice() else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let mut b = GitBranch {
                name: name.to_string(),
                current: *head == "*",
                upstream: upstream.to_string(),
                ..Default::default()
            };
            for part in track.split(',').map(str::trim) {
                if let Some(n) = part.strip_prefix("ahead ") {
                    b.ahead = count(n);
                } else if let Some(n) = part.strip_prefix("behind ") {
                    b.behind = count(n);
                }
            }
            local.push(b);
        }
        let out = self
            .read(cancel, &[&list[..], &[REMOTE, "refs/remotes"]].concat())
            .await?;
        let mut remote = Vec::new();
        for line in lossy(&out).split('\n') {
            let (name, symref) = line.split_once('\0').unwrap_or((line, ""));
            // origin/HEAD points at another remote branch and is not one itself.
            if symref.is_empty() && name.contains('/') {
                remote.push(name.to_string());
            }
        }
        Ok(GitBranches {
            local,
            remote: Some(remote),
        })
    }

    /// Lists the newest commits on HEAD. Pushed means a remote branch holds the
    /// commit, so moving the branch past it rewrites what others may have.
    pub async fn log(&self, cancel: &CancellationToken, limit: usize) -> Result<Vec<GitCommit>> {
        if !self.has_head(cancel).await {
            return Ok(Vec::new());
        }
        let limit = limit.to_string();
        let format = "--format=%H%x00%h%x00%s%x00%b%x00%an%x00%at%x1e";
        let out = lossy(&self.read(cancel, &["log", "-n", &limit, format]).await?);
        let pending = ["rev-list", "-n", &limit, "HEAD", "--not", "--remotes"];
        let pending = lossy(&self.read(cancel, &pending).await.unwrap_or_default());
        let unpushed: HashSet<&str> = pending.split_whitespace().collect();
        let mut commits = Vec::new();
        for rec in out.split('\x1e') {
            let f: Vec<&str> = rec.trim_start_matches('\n').split('\0').collect();
            let [hash, short, subject, body, author, when, ..] = f.as_slice() else {
                continue;
            };
            if hash.is_empty() {
                continue;
            }
            commits.push(GitCommit {
                hash: hash.to_string(),
                short: short.to_string(),
                subject: subject.to_string(),
                body: body.trim().to_string(),
                author: author.to_string(),
                when: count(when),
                pushed: !unpushed.contains(hash),
            });
        }
        Ok(commits)
    }

    /// Lists what one commit changed inside the project.
    pub async fn show(&self, cancel: &CancellationToken, hash: &str) -> Result<Vec<GitCommitFile>> {
        let mut base = vec![
            "diff-tree",
            "--no-commit-id",
            "-r",
            "--root",
            "--no-renames",
            "-z",
        ];
        let relative = format!("--relative={}", self.prefix);
        if !self.prefix.is_empty() {
            base.push(&relative);
        }
        let states = self
            .read(cancel, &[&base[..], &["--name-status", hash]].concat())
            .await?;
        let counts = self
            .read(cancel, &[&base[..], &["--numstat", hash]].concat())
            .await?;
        let (states, counts) = (lossy(&states), lossy(&counts));
        let mut files = Vec::new();
        let mut index = HashMap::new();
        let mut records = states.split('\0');
        while let (Some(letter), Some(path)) = (records.next(), records.next()) {
            let state = match letter {
                "A" => GitState::New,
                "D" => GitState::Deleted,
                _ => GitState::Changed,
            };
            index.insert(path, files.len());
            files.push(GitCommitFile {
                path: path.to_string(),
                state,
                ..Default::default()
            });
        }
        for rec in counts.split('\0') {
            let parts: Vec<&str> = rec.splitn(3, '\t').collect();
            let [added, removed, path] = parts.as_slice() else {
                continue;
            };
            let Some(&i) = index.get(path) else {
                continue;
            };
            files[i].binary = *added == "-";
            files[i].added = count(added);
            files[i].removed = count(removed);
        }
        Ok(files)
    }

    /// The project's uncommitted changes as one unified diff: what is staged,
    /// then what is not, then untracked files as new.
    pub async fn patch(&self, cancel: &CancellationToken, staged_only: bool) -> Result<String> {
        let mut out = lossy(&self.diff(cancel, true, &[]).await?);
        if staged_only {
            return Ok(out);
        }
        out.push_str(&lossy(&self.diff(cancel, false, &[]).await?));
        let others = self.others(cancel, &self.scope()).await?;
        let repo = self.clone();
        let add = move || {
            for path in &others {
                repo.add_untracked(path, &mut out);
            }
            out
        };
        tokio::task::spawn_blocking(add)
            .await
            .map_err(|e| Error::Other(e.to_string()))
    }

    fn add_untracked(&self, path: &str, out: &mut String) {
        let f = self.untracked(path);
        let (a, b) = (
            quote_path(&format!("a/{path}")),
            quote_path(&format!("b/{path}")),
        );
        // A link is told as git stores it, its target as the content, and what
        // it points to is never read.
        if f.link {
            let Some(target) = self
                .inside(path)
                .ok()
                .and_then(|p| std::fs::read_link(p).ok())
            else {
                return;
            };
            let target = lossy(target.as_os_str().as_encoded_bytes());
            // A final newline ends the last line rather than starting another,
            // and git leaves a count of one out of the hunk header.
            let (body, ended) = match target.strip_suffix('\n') {
                Some(body) => (body, true),
                None => (target.as_str(), false),
            };
            let lines: Vec<&str> = body.split('\n').collect();
            let count = if lines.len() > 1 {
                format!("1,{}", lines.len())
            } else {
                "1".into()
            };
            let _ = writeln!(
                out,
                "diff --git {a} {b}\nnew file mode 120000\n--- /dev/null\n+++ {b}\n@@ -0,0 +{count} @@"
            );
            for l in lines {
                let _ = writeln!(out, "+{l}");
            }
            if !ended {
                out.push_str("\\ No newline at end of file\n");
            }
            return;
        }
        let _ = writeln!(out, "diff --git {a} {b}\nnew file mode 100644");
        if f.binary {
            let _ = writeln!(out, "Binary files /dev/null and {b} differ");
            return;
        }
        let _ = writeln!(out, "--- /dev/null\n+++ {b}\n@@ -0,0 +1,{} @@", f.added);
        for l in f.hunks.iter().flat_map(|h| &h.shown.lines) {
            let _ = writeln!(out, "+{}", l.text);
        }
    }

    /// Lists the subjects of the newest commits, for matching a drafted
    /// message to the repository's own style.
    pub async fn subjects(&self, cancel: &CancellationToken, n: usize) -> Vec<String> {
        if !self.has_head(cancel).await {
            return Vec::new();
        }
        match self
            .read(cancel, &["log", "-n", &n.to_string(), "--format=%s"])
            .await
        {
            Ok(out) => lossy(&out)
                .trim_end_matches('\n')
                .split('\n')
                .map(String::from)
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Whether anything in the project is staged.
    pub async fn has_staged(&self, cancel: &CancellationToken) -> bool {
        let fixed = ["diff", "--cached", "--quiet"];
        self.read(cancel, &args(&fixed, &self.scope()))
            .await
            .is_err()
    }
}

/// Writes a path in a patch header the way git does: as is, or in double
/// quotes with C escapes when it holds a quote, a backslash or a control
/// character.
fn quote_path(p: &str) -> String {
    if !p.contains(|c: char| c.is_ascii_control() || c == '"' || c == '\\') {
        return p.to_string();
    }
    let mut q = String::from("\"");
    for c in p.chars() {
        match c {
            '"' | '\\' => q.extend(['\\', c]),
            '\n' => q.push_str("\\n"),
            '\t' => q.push_str("\\t"),
            c if c.is_ascii_control() => {
                let _ = write!(q, "\\{:03o}", c as u32);
            }
            c => q.push(c),
        }
    }
    q.push('"');
    q
}
