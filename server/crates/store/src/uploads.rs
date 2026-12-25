use crate::{Error, fail, new_file_id};
use gostd::{fs::op_error, path, text::cut};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, SystemTime};

/// How long a pasted file is kept. It is read when the message is sent, so
/// anything older was abandoned.
pub(crate) const UPLOAD_LIFE: Duration = Duration::from_secs(24 * 60 * 60);

/// The longest name kept, in bytes. A longer one is cut, its extension kept.
pub(crate) const MAX_UPLOAD_NAME: usize = 64;

/// Holds files that arrived as bytes, which is what a paste is. Each has a
/// folder of its own, so it can keep a name a person can read.
#[derive(Debug, Clone)]
pub struct Uploads {
    dir: String,
}

impl Uploads {
    pub fn open(dir: &str) -> Result<Uploads, Error> {
        if gostd::fs::make_private_dir(dir).is_err() {
            return fail(format!("Create {dir}: check the permissions on its parent"));
        }
        Ok(Uploads {
            dir: dir.to_owned(),
        })
    }

    /// Writes data under a name and returns the path to it. The name comes from
    /// outside, so it is reduced to its last element first.
    pub fn save(&self, name: &str, data: &[u8]) -> Result<String, Error> {
        let clean = path::clean(&format!("/{name}"));
        let name = match path::base(&clean) {
            "/" => "Pasted file",
            name => name,
        };
        let dir = path::join(&[&self.dir, &new_file_id()]);
        if let Err(e) = gostd::fs::make_private_dir(&dir) {
            return fail(format!(
                "Store the pasted file: {}",
                op_error("mkdir", &dir, &e)
            ));
        }
        let path = path::join(&[&dir, &trim_name(name)]);
        let made = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path);
        if let Err(e) = made.and_then(|mut f| f.write_all(data)) {
            let _ = fs::remove_dir_all(&dir);
            return fail(format!(
                "Store the pasted file: {}",
                op_error("open", &path, &e)
            ));
        }
        Ok(path)
    }

    /// Drops what earlier pastes left behind. What cannot be read is left.
    pub fn prune(&self) {
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let age = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
            if age.is_ok_and(|age| age >= UPLOAD_LIFE) {
                let path = entry.path();
                let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
            }
        }
    }
}

/// Cuts a long name before its extension.
fn trim_name(name: &str) -> String {
    if name.len() <= MAX_UPLOAD_NAME {
        return name.to_owned();
    }
    let ext = Some(path::ext(name))
        .filter(|e| e.len() <= 8)
        .unwrap_or_default();
    format!("{}{ext}", cut(name, MAX_UPLOAD_NAME - ext.len()))
}
