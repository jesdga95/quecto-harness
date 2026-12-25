//! Error text for file operations, as Go words it.

use std::io;

/// The system's text for an error, in lower case and without its number.
pub fn errno(e: &io::Error) -> String {
    let text = e.to_string();
    if e.raw_os_error().is_none() {
        return text;
    }
    let text = text.split(" (os error").next().unwrap_or_default();
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Creates a folder and its parents, readable by the user alone.
pub fn make_private_dir(dir: &str) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// A failed operation on a path: "open /x: no such file or directory".
pub fn op_error(op: &str, path: &str, e: &io::Error) -> String {
    format!("{op} {path}: {}", errno(e))
}

#[cfg(test)]
mod tests {
    #[test]
    fn errors_read_as_go_words_them() {
        let e = std::fs::File::open("/nope/x").unwrap_err();
        assert_eq!(
            super::op_error("open", "/nope/x", &e),
            "open /nope/x: no such file or directory"
        );
    }
}
