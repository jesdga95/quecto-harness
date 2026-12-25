use crate::{Error, Partial, Session, Summary, fail};
use config::{write_atomic, write_atomic_no_sync};
use gostd::{fs::op_error, path};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

/// The sessions on disk. Each id has a lock of its own, so two sessions never
/// wait for each other.
#[derive(Debug)]
pub struct Sessions {
    dir: String,
    index: RwLock<HashMap<String, Summary>>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sessions {
    /// Builds the index once. A file that does not parse is named and skipped,
    /// because one bad file must not stop the program.
    pub fn open(dir: &str) -> Result<Sessions, Error> {
        if gostd::fs::make_private_dir(dir).is_err() {
            return fail(format!("Create {dir}: check the permissions on its parent"));
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return fail(format!("Read {dir}: check the permissions on the folder"));
        };
        let mut index = HashMap::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let named = name
                .strip_suffix(".json")
                .is_some_and(|id| gostd::is_id("sess_", id));
            if !named || entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let path = path::join(&[dir, &name]);
            let read = fs::read(&path)
                .map_err(|e| op_error("open", &path, &e))
                .and_then(|raw| {
                    let session: Session = gostd::from_slice(&raw).map_err(|e| e.to_string())?;
                    Ok(session.summary(raw.len()))
                });
            match read {
                Ok(summary) if summary.id.is_empty() => {}
                Ok(summary) => {
                    index.insert(summary.id.clone(), summary);
                }
                Err(e) => {
                    gostd::process::warn(format_args!("sessions/{name}: {e}: the file is skipped"))
                }
            }
        }
        Ok(Sessions {
            dir: dir.to_owned(),
            index: RwLock::new(index),
            locks: Mutex::default(),
        })
    }

    fn matching(&self, keep: impl Fn(&Summary) -> bool) -> Vec<Summary> {
        let index = self.index.read().unwrap_or_else(PoisonError::into_inner);
        index.values().filter(|s| keep(s)).cloned().collect()
    }

    /// The sessions of one project, newest first, or every session when the
    /// project is empty. Subagent runs are reached through `children` alone.
    pub fn list(&self, project: &str) -> Vec<Summary> {
        let mut out =
            self.matching(|s| s.parent.is_empty() && (project.is_empty() || s.project == project));
        out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// The subagent runs one session launched, newest first.
    pub fn children(&self, parent: &str) -> Vec<Summary> {
        let mut out = self.matching(|s| !parent.is_empty() && s.parent == parent);
        out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn has(&self, id: &str) -> bool {
        self.index
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    pub fn load(&self, id: &str) -> Result<Session, Error> {
        if !gostd::is_id("sess_", id) {
            return Err(Error::NotFound);
        }
        let lock = self.lock_for(id);
        let _held = hold(&lock);
        let path = self.path(id);
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Error::NotFound),
            Err(e) => {
                return fail(format!(
                    "Read session {id}: {}",
                    op_error("open", &path, &e)
                ));
            }
        };
        gostd::from_slice(&raw).or_else(|e| {
            fail(format!(
                "Read session {id}: {e}: the file is not valid JSON"
            ))
        })
    }

    /// Writes the file, flushes it to the disk and refreshes the index.
    pub fn save(&self, session: &Session) -> Result<(), Error> {
        self.write(session, true)
    }

    /// `save` without the flush to the disk.
    pub fn save_no_sync(&self, session: &Session) -> Result<(), Error> {
        self.write(session, false)
    }

    fn write(&self, session: &Session, sync: bool) -> Result<(), Error> {
        let id = &session.id;
        if id.is_empty() {
            return fail("Save session: the session has no id");
        }
        let mut data = match gojson::to_vec(session) {
            Ok(data) => data,
            Err(e) => return fail(format!("Save session {id}: {e}")),
        };
        data.push(b'\n');
        let write = if sync {
            write_atomic
        } else {
            write_atomic_no_sync
        };
        {
            let lock = self.lock_for(id);
            let _held = hold(&lock);
            write(&self.path(id), &data, 0o600).map_err(|e| Error::Other(e.to_string()))?;
        }
        let mut index = self.index.write().unwrap_or_else(PoisonError::into_inner);
        index.insert(id.clone(), session.summary(data.len()));
        Ok(())
    }

    /// Writes what the turn under way has streamed, beside the session's file. A
    /// deleted session gets none.
    pub fn save_partial(&self, id: &str, partial: &Partial) -> Result<(), Error> {
        let data = match gojson::to_vec(partial) {
            Ok(data) => data,
            Err(e) => return fail(format!("Save the reply of session {id}: {e}")),
        };
        let lock = self.lock_for(id);
        let _held = hold(&lock);
        if !std::path::Path::new(&self.path(id)).exists() {
            return Ok(());
        }
        write_atomic_no_sync(&self.partial_path(id), &data, 0o600)
            .map_err(|e| Error::Other(e.to_string()))
    }

    /// What a turn left when the harness stopped under it. A file that does not
    /// parse still says that a turn was running.
    pub fn partial(&self, id: &str) -> Option<Partial> {
        let raw = fs::read(self.partial_path(id)).ok()?;
        Some(gostd::from_slice(&raw).unwrap_or_default())
    }

    pub fn drop_partial(&self, id: &str) {
        let _ = fs::remove_file(self.partial_path(id));
    }

    fn partial_path(&self, id: &str) -> String {
        path::join(&[&self.dir, &format!("{id}.partial")])
    }

    /// The side folder holding one session's saved tool output.
    fn files_dir(&self, id: &str) -> String {
        path::join(&[&self.dir, &format!("{id}.files")])
    }

    /// Where a session's cut-off tool output is saved whole. It goes when the
    /// session does.
    pub fn spill_dir(&self, id: &str) -> String {
        path::join(&[&self.files_dir(id), "spill"])
    }

    pub fn delete(&self, id: &str) -> Result<(), Error> {
        if !gostd::is_id("sess_", id) {
            return Err(Error::NotFound);
        }
        let path = self.path(id);
        let removed = {
            let lock = self.lock_for(id);
            let _held = hold(&lock);
            let removed = fs::remove_file(&path);
            self.drop_partial(id);
            match fs::remove_dir_all(self.files_dir(id)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    gostd::process::warn(format_args!(
                        "sessions/{id}.files: {}: the folder is left behind",
                        gostd::errno(&e)
                    ));
                }
                _ => {}
            }
            removed
        };
        let missing = match removed {
            Ok(()) => false,
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => {
                return fail(format!(
                    "Delete session {id}: {}",
                    op_error("remove", &path, &e)
                ));
            }
        };
        self.index
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        hold(&self.locks).remove(id);
        if missing {
            Err(Error::NotFound)
        } else {
            Ok(())
        }
    }

    fn path(&self, id: &str) -> String {
        path::join(&[&self.dir, &format!("{id}.json")])
    }

    fn lock_for(&self, id: &str) -> Arc<Mutex<()>> {
        hold(&self.locks).entry(id.to_owned()).or_default().clone()
    }
}
