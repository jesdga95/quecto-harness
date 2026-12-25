use crate::{Error, fail};
use gostd::{fs::op_error, path};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;

/// Marks a file whose removal failed. Nothing refers to it, and opening the
/// store deletes it again.
const ASIDE: &str = ".removing";

/// Holds the attachments that are not text: one file each, named by an id the
/// session entry carries.
#[derive(Debug, Clone)]
pub struct Files {
    dir: String,
}

pub fn new_file_id() -> String {
    format!("file_{}", gostd::base32_id::<10>(16))
}

fn create(path: &str) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

impl Files {
    /// Opens the store and deletes the files `discard` set aside.
    pub fn open(dir: &str) -> Result<Files, Error> {
        if gostd::fs::make_private_dir(dir).is_err() {
            return fail(format!("Create {dir}: check the permissions on its parent"));
        }
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let id = name.to_str().and_then(|n| n.strip_suffix(ASIDE));
            if id.is_some_and(|id| gostd::is_id("file_", id)) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(Files {
            dir: dir.to_owned(),
        })
    }

    /// Copies a file into the store and returns its id and size.
    pub fn put(&self, src: &str) -> Result<(String, i64), Error> {
        let Ok(mut input) = File::open(src) else {
            return fail(format!("Read {src}: check the permissions on the file"));
        };
        let id = new_file_id();
        let path = path::join(&[&self.dir, &id]);
        let mut out = match create(&path) {
            Ok(out) => out,
            Err(e) => return fail(format!("Store {src}: {}", op_error("open", &path, &e))),
        };
        match io::copy(&mut input, &mut out) {
            Ok(n) => Ok((id, n as i64)),
            Err(e) => {
                let _ = fs::remove_file(&path);
                fail(format!("Store {src}: {}", gostd::errno(&e)))
            }
        }
    }

    /// Stores data as a new file and returns its id and size.
    pub fn put_bytes(&self, data: &[u8]) -> Result<(String, i64), Error> {
        let id = new_file_id();
        let path = path::join(&[&self.dir, &id]);
        match create(&path).and_then(|mut f| f.write_all(data)) {
            Ok(()) => Ok((id, data.len() as i64)),
            Err(e) => {
                let _ = fs::remove_file(&path);
                fail(format!(
                    "Store a file of {} bytes: {}",
                    data.len(),
                    op_error("open", &path, &e)
                ))
            }
        }
    }

    pub fn read(&self, id: &str) -> Result<Vec<u8>, Error> {
        let path = self.path(id)?;
        fs::read(&path).map_err(|e| Error::Other(op_error("open", &path, &e)))
    }

    /// The file an id names. An id this store would not have made is refused
    /// rather than joined onto the folder.
    pub fn path(&self, id: &str) -> Result<String, Error> {
        if !gostd::is_id("file_", id) {
            return fail("No file with that id");
        }
        Ok(path::join(&[&self.dir, id]))
    }

    /// Deletes one file. One that is already gone is not an error.
    pub fn remove(&self, id: &str) -> Result<(), Error> {
        let path = self.path(id)?;
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => fail(op_error("remove", &path, &e)),
            _ => Ok(()),
        }
    }

    /// Deletes files nothing refers to any more. One that cannot be deleted is
    /// renamed, so the next start deletes it again. Returns the paths set aside
    /// and the paths it could neither delete nor rename.
    pub fn discard(&self, ids: &[String]) -> (Vec<String>, Vec<String>) {
        let (mut aside, mut stuck) = (Vec::new(), Vec::new());
        for id in ids {
            let Ok(path) = self.path(id) else { continue };
            if self.remove(id).is_ok() {
                continue;
            }
            let to = format!("{path}{ASIDE}");
            if fs::rename(&path, &to).is_ok() {
                aside.push(to);
            } else {
                stuck.push(path);
            }
        }
        (aside, stuck)
    }
}
