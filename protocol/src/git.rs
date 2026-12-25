//! The Git panel's reads and writes.

use crate::de::{empty, null_default};

open_enum! {
    /// What happened to a file on one side of the index.
    pub enum GitState { Changed = "changed", New = "new", Deleted = "deleted", Untracked = "untracked", Conflict = "conflict", }
    pub enum DiffKind { Context = "context", Added = "added", Removed = "removed", }
}

wire! {
    pub struct DiffLine {
        pub kind: DiffKind,
        pub text: String,
    }

    pub struct GitHunk {
        pub old_start: i64,
        pub old_lines: i64,
        pub new_start: i64,
        pub new_lines: i64,
        #[serde(skip_serializing_if = "empty")]
        pub section: String,
        pub lines: Vec<DiffLine>,
    }

    pub struct GitFile {
        pub path: String,
        pub state: GitState,
        #[serde(skip_serializing_if = "empty")]
        pub binary: bool,
        #[serde(skip_serializing_if = "empty")]
        pub link: bool,
        pub added: i64,
        pub removed: i64,
        pub omitted: i64,
        pub hunks: Option<Vec<GitHunk>>,
    }

    pub struct GitStatus {
        pub branch: String,
        pub detached: bool,
        pub head: String,
        #[serde(skip_serializing_if = "empty")]
        pub upstream: String,
        pub ahead: i64,
        pub behind: i64,
        pub remotes: bool,
        pub staged: Vec<GitFile>,
        pub unstaged: Vec<GitFile>,
        pub hidden: i64,
    }

    pub struct Git {
        pub available: Option<bool>,
        pub repo: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub status: Option<GitStatus>,
    }

    pub struct GitCommit {
        pub hash: String,
        pub short: String,
        pub subject: String,
        #[serde(skip_serializing_if = "empty")]
        pub body: String,
        pub author: String,
        /// Seconds since the epoch.
        pub when: i64,
        pub pushed: bool,
    }

    pub struct GitLog {
        pub commits: Vec<GitCommit>,
    }

    pub struct GitCommitFile {
        pub path: String,
        pub state: GitState,
        pub added: i64,
        pub removed: i64,
        #[serde(skip_serializing_if = "empty")]
        pub binary: bool,
    }

    pub struct GitShow {
        pub files: Vec<GitCommitFile>,
    }

    pub struct GitBranch {
        pub name: String,
        pub current: bool,
        #[serde(skip_serializing_if = "empty")]
        pub upstream: String,
        pub ahead: i64,
        pub behind: i64,
    }

    pub struct GitBranches {
        pub local: Vec<GitBranch>,
        pub remote: Option<Vec<String>>,
    }

    pub struct GitPatch {
        pub patch: String,
    }

    pub struct GitActionReply {
        pub ok: bool,
        #[serde(skip_serializing_if = "empty")]
        pub hash: String,
        #[serde(skip_serializing_if = "empty")]
        pub push_error: String,
    }

    pub struct GitDraft {
        pub summary: String,
        pub body: String,
    }
}

request! {
    pub struct GitHunkRef {
        #[serde(deserialize_with = "null_default")]
        pub path: String,
        #[serde(deserialize_with = "null_default")]
        pub staged: bool,
        #[serde(deserialize_with = "null_default")]
        pub old_start: i64,
        #[serde(deserialize_with = "null_default")]
        pub old_lines: i64,
        #[serde(deserialize_with = "null_default")]
        pub new_start: i64,
        #[serde(deserialize_with = "null_default")]
        pub new_lines: i64,
    }

    /// The body of POST /api/git/{op} and /api/git/init. Each operation reads its own fields.
    pub struct GitAction {
        #[serde(deserialize_with = "null_default")]
        pub project: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub paths: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub hunk: Option<GitHunkRef>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub action: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub amend: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub all: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub push: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub branch: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub create: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub start: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub stash: Option<bool>,
    }
}
