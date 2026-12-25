//! Slash-separated paths as Go handles them, and folders compared by what they
//! are on the disk rather than by their spelling.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::{fs, io};

pub fn is_abs(p: &str) -> bool {
    p.starts_with('/')
}

/// The shortest path with the same meaning, worked out from the text alone.
pub fn clean(p: &str) -> String {
    let rooted = is_abs(p);
    let mut parts: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => match parts.last() {
                Some(&last) if last != ".." => {
                    parts.pop();
                }
                _ if rooted => {}
                _ => parts.push(".."),
            },
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    match (rooted, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".to_owned(),
        (false, false) => joined,
    }
}

/// The elements joined and cleaned. Empty ones are left out.
pub fn join(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    clean(&parts.join("/"))
}

/// The last element, "." for an empty path and "/" for the root.
pub fn base(p: &str) -> &str {
    if p.is_empty() {
        return ".";
    }
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    &trimmed[trimmed.rfind('/').map_or(0, |i| i + 1)..]
}

/// Everything before the last element.
pub fn dir(p: &str) -> String {
    clean(&p[..p.rfind('/').map_or(0, |i| i + 1)])
}

/// The extension with its dot, or nothing.
pub fn ext(p: &str) -> &str {
    let name = &p[p.rfind('/').map_or(0, |i| i + 1)..];
    name.rfind('.').map_or("", |i| &name[i..])
}

/// The path made absolute against the working directory.
pub fn abs(p: &str) -> io::Result<String> {
    if is_abs(p) {
        return Ok(clean(p));
    }
    let wd = std::env::current_dir()?;
    Ok(join(&[&wd.to_string_lossy(), p]))
}

/// The path with its links followed. Every element has to exist, and one that
/// is not a link keeps the spelling it was given.
pub fn eval_symlinks(path: &str) -> io::Result<String> {
    let mut path = path.to_owned();
    let mut root = usize::from(is_abs(&path));
    let mut dest = path[..root].to_owned();
    let mut end = root;
    let mut walked = 0;
    loop {
        let start = end + path[end..].bytes().take_while(|b| *b == b'/').count();
        end = start + path[start..].bytes().take_while(|b| *b != b'/').count();
        let part = path[start..end].to_owned();
        match part.as_str() {
            "" => return Ok(clean(&dest)),
            "." => continue,
            ".." => {
                let last = dest.rfind('/').filter(|r| *r >= root);
                match last {
                    Some(r) if &dest[r + 1..] != ".." => dest.truncate(r),
                    _ => {
                        if dest.len() > root {
                            dest.push('/');
                        }
                        dest.push_str("..");
                    }
                }
                continue;
            }
            _ => {}
        }
        if !dest.is_empty() && !dest.ends_with('/') {
            dest.push('/');
        }
        dest.push_str(&part);
        let info = fs::symlink_metadata(&dest)?;
        if !info.is_symlink() {
            if !info.is_dir() && end < path.len() {
                return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
            }
            continue;
        }
        walked += 1;
        if walked > 255 {
            return Err(io::Error::other("EvalSymlinks: too many links"));
        }
        let link = fs::read_link(&dest)?.to_string_lossy().into_owned();
        let rest = path.split_off(end);
        if is_abs(&link) {
            root = 1;
            end = 1;
            dest.replace_range(.., "/");
        } else {
            let parent = dest.rfind('/').filter(|r| *r >= root);
            dest.truncate(parent.unwrap_or(root));
            end = 0;
        }
        path = link + &rest;
    }
}

/// The path with the links of its deepest existing folder followed, for a file
/// that may not be there yet.
pub fn resolve_existing(path: &str) -> String {
    let path = clean(path);
    let mut head = path.as_str();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = eval_symlinks(head) {
            rest.push(real.as_str());
            rest.reverse();
            return join(&rest);
        }
        let Some(i) = head.rfind('/') else {
            return path;
        };
        rest.push(&head[i + 1..]);
        if i == 0 {
            head = "/";
        } else {
            head = &head[..i];
        }
    }
}

/// What a path is on the disk, whatever it was reached by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    dev: u64,
    ino: u64,
}

/// The identity of what a path leads to, or None when nothing is there.
pub fn identity(path: impl AsRef<Path>) -> Option<Identity> {
    let info = fs::metadata(path).ok()?;
    Some(Identity {
        dev: info.dev(),
        ino: info.ino(),
    })
}

/// Whether two paths lead to the same thing on the disk.
pub fn same(a: &str, b: &str) -> bool {
    identity(a).is_some_and(|i| identity(b) == Some(i))
}

/// Whether a path is a folder or lies under it, comparing each folder on the
/// way by identity. Links are followed, and the path need not exist.
pub fn inside(path: &str, folder: &str) -> bool {
    let Some(want) = identity(folder) else {
        let (path, folder) = (resolve_existing(path), resolve_existing(folder));
        return path == folder
            || folder == "/"
            || path
                .strip_prefix(&folder)
                .is_some_and(|r| r.starts_with('/'));
    };
    Path::new(&resolve_existing(path))
        .ancestors()
        .any(|p| identity(p) == Some(want))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_read_as_go_reads_them() {
        for (p, want) in [
            ("", "."),
            ("/", "/"),
            ("a//b/./c/..", "a/b"),
            ("/../a", "/a"),
            ("../../a/..", "../.."),
            ("/a/", "/a"),
            ("a/..", "."),
        ] {
            assert_eq!(clean(p), want, "{p}");
        }
        assert_eq!(
            (join(&["a", "", "../b"]), join(&["", ""])),
            ("b".into(), String::new())
        );
        assert_eq!(
            (base("/a/b/"), base("/"), base(""), base("a")),
            ("b", "/", ".", "a")
        );
        assert_eq!(
            (dir("/a/b"), dir("a"), dir("/a"), dir("/a/b/")),
            ("/a".into(), ".".into(), "/".into(), "/a/b".into())
        );
        assert_eq!(
            (ext("a/b.tar.gz"), ext("a.d/b"), ext(".x")),
            (".gz", "", ".x")
        );
    }

    #[test]
    fn links_are_followed() {
        let tmp = eval_symlinks(&std::env::temp_dir().to_string_lossy()).unwrap();
        let root = join(&[&tmp, &format!("gostd-{}", crate::base32_id::<10>(16))]);
        fs::create_dir_all(join(&[&root, "a/b"])).unwrap();
        fs::write(join(&[&root, "a/f"]), "x").unwrap();
        for (to, at) in [("a", "rel"), ("../a/b", "a/up"), ("loop", "loop")] {
            std::os::unix::fs::symlink(to, join(&[&root, at])).unwrap();
        }
        std::os::unix::fs::symlink(join(&[&root, "a"]), join(&[&root, "abs"])).unwrap();
        let at = |p: &str| format!("{root}/{p}");
        for (p, want) in [
            ("rel/b", "a/b"),
            ("abs/up", "a/b"),
            ("abs/up/../f", "a/f"),
            ("rel/../abs/./f", "a/f"),
            ("a/b/..", "a"),
        ] {
            assert_eq!(eval_symlinks(&at(p)).unwrap(), at(want), "{p}");
        }
        for p in ["loop", "a/none", "a/f/x", "none/.."] {
            assert!(eval_symlinks(&at(p)).is_err(), "{p}");
        }
        assert_eq!(resolve_existing(&at("rel/new/x")), at("a/new/x"));
        assert!(inside(&at("rel/new/x"), &at("a")) && inside(&at("abs"), &at("a")));
        assert!(!inside(&at("rel"), &at("a/b")) && !inside(&at("ab"), &at("a")));
        assert!(inside(&at("new/x"), &at("new")) && !inside(&at("newer"), &at("new")));
        assert!(same(&at("rel"), &at("abs")) && !same(&at("none"), &at("none")));
        if cfg!(target_os = "macos") {
            assert!(inside(&at("A/new"), &at("a")));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
