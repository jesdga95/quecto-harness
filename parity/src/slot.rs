//! The share of `tools/slots/capture` a native capture holds, so that a speed
//! test waits for captures under way and no capture starts while one runs.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

/// Held until dropped. `None` inside a speed test, which holds the whole file.
pub(crate) fn capture() -> Result<Option<File>> {
    if std::env::var_os("QUIET_HELD").is_some() {
        return Ok(None);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let quiet = root.join(".quiet-lock");
    let path = root.join("tools/slots/capture");
    loop {
        // A speed test waiting for the file must not be overtaken for ever.
        while quiet.is_dir() {
            std::thread::sleep(Duration::from_secs(1));
        }
        let file = File::options()
            .append(true)
            .create(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        file.lock_shared()
            .with_context(|| format!("lock {}", path.display()))?;
        if !quiet.is_dir() {
            return Ok(Some(file));
        }
    }
}
