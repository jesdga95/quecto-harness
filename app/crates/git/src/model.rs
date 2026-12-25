//! What the section says about a repository: letters, notes, ages, confirm
//! texts and the message a commit is made with.

use client::protocol::{GitFile, GitHunk, GitHunkRef, GitState, GitStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Staged,
    Unstaged,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Staged => "staged",
            Side::Unstaged => "unstaged",
        }
    }

    pub fn files(self, status: &GitStatus) -> &[GitFile] {
        match self {
            Side::Staged => &status.staged,
            Side::Unstaged => &status.unstaged,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Changed,
    New,
    Deleted,
    Untracked,
    Conflict,
}

pub fn badge(state: &GitState) -> (&'static str, Tone) {
    match state {
        GitState::New => ("A", Tone::New),
        GitState::Deleted => ("D", Tone::Deleted),
        GitState::Untracked => ("U", Tone::Untracked),
        GitState::Conflict => ("C", Tone::Conflict),
        _ => ("M", Tone::Changed),
    }
}

/// The folder part, with its slash, and the file's name.
pub fn split(path: &str) -> (&str, &str) {
    path.split_at(path.rfind('/').map_or(0, |at| at + 1))
}

pub fn drawable(f: &GitFile) -> bool {
    f.hunks.as_ref().is_some_and(|h| !h.is_empty())
}

/// What stands in place of the counts, when there is no patch to count.
pub fn note(f: &GitFile) -> Option<&'static str> {
    if f.state == GitState::Conflict {
        Some("Conflict")
    } else if f.link {
        Some("Link")
    } else if f.binary {
        Some("Binary")
    } else if !drawable(f) && f.state == GitState::Deleted {
        Some("Deleted")
    } else {
        None
    }
}

pub fn branch_name(status: &GitStatus) -> String {
    match (status.detached, status.head.is_empty()) {
        (false, _) => status.branch.clone(),
        (true, false) => status.head.clone(),
        (true, true) => "Detached".into(),
    }
}

/// Paths with a change on either side.
pub fn changed_paths(status: &GitStatus) -> usize {
    let mut paths: Vec<&str> = status
        .staged
        .iter()
        .chain(&status.unstaged)
        .map(|f| f.path.as_str())
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths.len()
}

/// How many files a commit would hold.
pub fn commit_count(status: &GitStatus) -> usize {
    if status.staged.is_empty() {
        changed_paths(status)
    } else {
        status.staged.len()
    }
}

/// How long ago, with both times in epoch seconds.
pub fn ago(when: i64, now: i64) -> String {
    use client::js::round;
    let min = round((now - when) as f64 / 60.0);
    if min < 1 {
        return "Just now".into();
    }
    if min < 60 {
        return format!("{min} min ago");
    }
    let hours = round(min as f64 / 60.0);
    if hours < 24 {
        return format!("{hours} h ago");
    }
    match round(hours as f64 / 24.0) {
        1 => "Yesterday".into(),
        days if days < 30 => format!("{days} days ago"),
        _ => date(when),
    }
}

/// Month/day/year of a time, in UTC.
fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{month}/{day}/{year}")
}

pub fn discard_body(untracked: bool) -> (&'static str, &'static str) {
    if untracked {
        (
            "Files git does not track are deleted, and the rest go back to how they were staged or committed. This cannot be undone.",
            "Delete and discard",
        )
    } else {
        (
            "The changes go back to how they were staged or committed. This cannot be undone.",
            "Discard",
        )
    }
}

pub fn hunk_ref(path: &str, side: Side, h: &GitHunk) -> GitHunkRef {
    GitHunkRef {
        path: path.into(),
        staged: side == Side::Staged,
        old_start: h.old_start,
        old_lines: h.old_lines,
        new_start: h.new_start,
        new_lines: h.new_lines,
    }
}

pub fn commit_message(summary: &str, body: &str) -> String {
    match body.trim() {
        "" => summary.trim().into(),
        body => format!("{}\n\n{body}", summary.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_as_the_history_shows_them() {
        let now = 1_700_000_000;
        assert_eq!(ago(now - 20, now), "Just now");
        assert_eq!(ago(now - 600, now), "10 min ago");
        assert_eq!(ago(now - 7200, now), "2 h ago");
        assert_eq!(ago(now - 86_400, now), "Yesterday");
        assert_eq!(ago(now - 86_400 * 5, now), "5 days ago");
        assert_eq!(ago(0, now), "1/1/1970");
        assert_eq!(ago(951_782_400, now), "2/29/2000");
    }

    #[test]
    fn a_message_is_the_summary_and_then_the_description() {
        assert_eq!(commit_message(" Fix it ", " \n"), "Fix it");
        assert_eq!(commit_message("Fix it", "Why.\n"), "Fix it\n\nWhy.");
    }

    #[test]
    fn a_file_on_both_sides_is_committed_once() {
        let file = |path: &str| GitFile {
            path: path.into(),
            ..Default::default()
        };
        let mut status = GitStatus {
            unstaged: vec![file("a"), file("b")],
            ..Default::default()
        };
        assert_eq!(commit_count(&status), 2);
        status.staged = vec![file("a")];
        assert_eq!(commit_count(&status), 1);
        assert_eq!(changed_paths(&status), 2);
        assert_eq!(split("x/y/z.rs"), ("x/y/", "z.rs"));
        assert_eq!(split("z.rs"), ("", "z.rs"));
    }
}
