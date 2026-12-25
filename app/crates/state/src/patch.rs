//! A hunk's header as `diff -u` writes it.

use client::protocol::GitHunk;

pub fn hunk_header(hunk: &GitHunk) -> String {
    let start = |count, at| if count == 0 { 0 } else { at };
    let (old, new) = (hunk.old_lines, hunk.new_lines);
    let head = format!(
        "@@ -{},{old} +{},{new} @@",
        start(old, hunk.old_start),
        start(new, hunk.new_start)
    );
    if hunk.section.is_empty() {
        head
    } else {
        format!("{head} {}", hunk.section)
    }
}
