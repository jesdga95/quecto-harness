//! One app per state folder. A second launch asks the first to come forward.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

fn socket(home: &Path) -> PathBuf {
    let mut hash = DefaultHasher::new();
    home.hash(&mut hash);
    // A socket path has about a hundred bytes, too few for any state folder.
    std::env::temp_dir().join(format!("quecto-{:016x}.sock", hash.finish()))
}

pub enum Instance {
    /// This is the only one. Each later launch sends on the channel.
    First(mpsc::Receiver<()>),
    /// Another is running and has been told to show itself.
    Second,
}

pub fn claim(home: &Path) -> std::io::Result<Instance> {
    let path = socket(home);
    if let Ok(mut running) = UnixStream::connect(&path) {
        let _ = running.write_all(b"show");
        return Ok(Instance::Second);
    }
    // Nothing answers, so a socket left here is from a process that has gone.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            if stream.is_ok() && send.send(()).is_err() {
                break;
            }
        }
    });
    Ok(Instance::First(receive))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_second_claim_wakes_the_first() {
        let home = PathBuf::from(format!("/nonexistent/{}", std::process::id()));
        let Instance::First(shown) = claim(&home).unwrap() else {
            panic!("expected to be first");
        };
        assert!(matches!(claim(&home).unwrap(), Instance::Second));
        shown.recv_timeout(Duration::from_secs(2)).unwrap();
        let _ = std::fs::remove_file(socket(&home));
    }
}
