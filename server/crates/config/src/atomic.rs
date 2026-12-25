//! Replaces a file whole, so a crash never leaves a half-written one.

use crate::Error;
use gostd::{fs::op_error, path};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

/// Replaces a file and flushes it to the disk before returning. The temporary
/// file is made in the same folder, so the rename stays on one filesystem.
pub fn write_atomic(path: &str, data: &[u8], mode: u32) -> Result<(), Error> {
    write(path, data, mode, true)
}

/// `write_atomic` without the flush. A process that dies leaves the old file or
/// the new one; only losing power can lose the write.
pub fn write_atomic_no_sync(path: &str, data: &[u8], mode: u32) -> Result<(), Error> {
    write(path, data, mode, false)
}

fn write(path: &str, data: &[u8], mode: u32, sync: bool) -> Result<(), Error> {
    replace(path, data, mode, sync).map_err(|e| {
        Error::Other(format!(
            "Write {path}: {e}: check the permissions on the state directory"
        ))
    })
}

fn replace(path: &str, data: &[u8], mode: u32, sync: bool) -> Result<(), String> {
    let dir = path::dir(path);
    let (tmp, mut file) = temp(&dir, path::base(path))?;
    let named = |op: &'static str| {
        let tmp = tmp.clone();
        move |e: io::Error| op_error(op, &tmp, &e)
    };
    let written = (|| {
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(named("chmod"))?;
        file.write_all(data).map_err(named("write"))?;
        if sync {
            file.sync_all().map_err(named("sync"))?;
        }
        fs::rename(&tmp, path).map_err(|e| op_error("rename", &format!("{tmp} {path}"), &e))
    })();
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    } else if sync {
        // Flushes the entry the rename changed, so a crash cannot bring back the
        // old file. A filesystem that refuses this has nothing more to offer.
        let _ = fs::File::open(&dir).and_then(|d| d.sync_all());
    }
    written
}

fn temp(dir: &str, base: &str) -> Result<(String, fs::File), String> {
    let mut tries = 0;
    loop {
        let name = format!(".tmp-{base}-{}", u32::from_ne_bytes(gostd::random()));
        let tmp = path::join(&[dir, &name]);
        let made = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp);
        match made {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 10_000 => tries += 1,
            Err(e) => return Err(op_error("open", &tmp, &e)),
        }
    }
}
