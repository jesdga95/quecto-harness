//! A server process of a test's own.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Killed when it is dropped.
pub struct Server {
    child: Child,
    home: PathBuf,
}

/// An address nothing listens on.
pub fn free_address() -> String {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a port")
        .to_string()
}

impl Server {
    /// Waits until the server has written its address. What it prints is added
    /// to `log`, and `env` is set over the test's own environment.
    pub fn start(
        binary: &Path,
        home: &Path,
        listen: &str,
        env: &[(String, String)],
        log: &Path,
    ) -> Server {
        let _ = std::fs::remove_file(home.join("url"));
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .expect("a log");
        let child = Command::new(binary)
            .args(["--listen", listen, "--no-open"])
            .envs(env.iter().map(|(k, v)| (k, v)))
            .env("QUECTO_HARNESS_HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().expect("clone")))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("the server starts");
        let server = Server {
            child,
            home: home.to_owned(),
        };
        let end = Instant::now() + Duration::from_secs(20);
        while !server.url().contains("token=") {
            assert!(Instant::now() < end, "the server wrote no address");
            std::thread::sleep(Duration::from_millis(20));
        }
        server
    }

    /// The address with its token, empty until the server has written it.
    pub fn url(&self) -> String {
        let url = std::fs::read_to_string(self.home.join("url")).unwrap_or_default();
        url.trim().to_owned()
    }

    /// Sends a signal by name and waits for the server to end.
    pub fn signal(mut self, name: &str) {
        let _ = Command::new("/bin/kill")
            .args([&format!("-{name}"), &self.child.id().to_string()])
            .status();
        let end = Instant::now() + Duration::from_secs(12);
        while Instant::now() < end {
            if self.child.try_wait().is_ok_and(|s| s.is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the server did not end on {name}");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
