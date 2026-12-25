//! A file for what the media frameworks can only read from disk, so that no
//! address or token of the server's reaches them.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// A temporary copy, removed when dropped.
pub struct TempMedia(PathBuf);

impl TempMedia {
    /// `extension` tells AVFoundation the container.
    pub fn new(bytes: &[u8], extension: &str) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let extension: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let stamp = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "quecto-harness-{}-{stamp}-{}.{extension}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let media = Self(path);
        file.write_all(bytes)?;
        Ok(media)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempMedia {
    fn drop(&mut self) {
        fs::remove_file(&self.0).ok();
    }
}
