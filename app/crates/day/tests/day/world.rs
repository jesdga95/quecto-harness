//! One part's own folder, its server process and the programs that stand in
//! for the desktop's.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use client::Client;
use serde_json::{Value, json};

use testkit::model::Model;
use testkit::server::{Server, free_address};

use crate::relay::Relay;

pub const MAIN: &str = "agt_aaaaaaaaaaaaaaaa";
pub const HELPER: &str = "agt_bbbbbbbbbbbbbbbb";

pub struct World {
    pub root: PathBuf,
    pub home: PathBuf,
    pub project: PathBuf,
    pub model: Model,
    pub server: Option<Server>,
    /// Between the app and the server, in the part that asks for it.
    pub relay: Option<Relay>,
    listen: String,
    binary: PathBuf,
}

pub fn write(path: &Path, body: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
    std::fs::write(path, body).expect("a file");
}

impl World {
    /// A folder with one project and no configuration.
    pub fn new(root: &Path) -> World {
        let root = root.canonicalize().expect("the part's folder");
        let world = World {
            home: root.join("home"),
            project: root.join("work/heron"),
            model: Model::start(),
            server: None,
            relay: None,
            listen: free_address(),
            binary: std::env::var_os("DAY_SERVER")
                .expect("DAY_SERVER names the server")
                .into(),
            root,
        };
        for dir in [&world.home, &world.project, &world.root.join("user")] {
            std::fs::create_dir_all(dir).expect("a folder");
        }
        write(
            &world.root.join("user/.gitconfig"),
            "[user]\n\tname = Day Test\n\temail = day@example.test\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n",
        );
        // The dialogs answer with what a test put in `pick`, and the desktop's
        // programs only write down what they were asked.
        for (name, body) in [
            ("osascript", "cat \"$DAY_ROOT/pick\" 2>/dev/null"),
            ("open", ":"),
            ("pbcopy", ":"),
            ("launchctl", ":"),
        ] {
            let path = world.root.join("bin").join(name);
            let log = format!("echo \"{name} $*\" >> \"$DAY_ROOT/desktop.log\"");
            write(&path, format!("#!/bin/sh\n{log}\n{body}\n"));
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("a mode");
        }
        world
    }

    /// The usual configuration: two agents on the scripted model.
    pub fn configure(&self, more: Value) {
        let agent = |id: &str, name: &str, calls: Value| {
            json!({"id": id, "name": name, "enabled": true, "url": self.model.url,
                "key": "sk-day", "protocol": "llamacpp", "model": "test-model",
                "concurrency": 4, "calls": calls})
        };
        let mut config = json!({
            "listen": self.listen,
            "agents": [agent(MAIN, "Main", json!([HELPER])), agent(HELPER, "Helper", json!([]))],
            "agent": MAIN,
            "permissions": "full",
            "projects": [self.project],
        });
        for (k, v) in more.as_object().cloned().unwrap_or_default() {
            config[k] = v;
        }
        write(&self.home.join("config.json"), config.to_string());
    }

    /// What the next file or folder dialog answers with.
    pub fn pick(&self, paths: &[&Path]) {
        let lines: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        write(&self.root.join("pick"), lines.join("\n"));
    }

    pub fn desktop(&self) -> String {
        std::fs::read_to_string(self.root.join("desktop.log")).unwrap_or_default()
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let at = |p: &str| self.root.join(p).display().to_string();
        vec![
            ("PATH".into(), format!("{}:{path}", at("bin"))),
            ("HOME".into(), at("user")),
            ("DAY_ROOT".into(), self.root.display().to_string()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            // Whatever is not on this machine goes to the model, which notes it.
            ("HTTP_PROXY".into(), self.model.url.clone()),
            ("HTTPS_PROXY".into(), self.model.url.clone()),
            ("ALL_PROXY".into(), self.model.url.clone()),
            (
                "QUECTO_HARNESS_HOME".into(),
                self.home.display().to_string(),
            ),
        ]
    }

    /// Starts the server, always at the same address, and waits until it answers.
    pub fn serve(&mut self) {
        let log = self.root.join("server.log");
        let server = Server::start(&self.binary, &self.home, &self.listen, &self.env(), &log);
        let end = Instant::now() + Duration::from_secs(20);
        while !shell::server::reachable(&server.url()) {
            assert!(Instant::now() < end, "the server does not answer");
            std::thread::sleep(Duration::from_millis(20));
        }
        self.server = Some(server);
    }

    /// Starts the server again on another port, with a new relay before it, as
    /// a server the app starts itself comes back.
    pub fn serve_elsewhere(&mut self) {
        self.listen = free_address();
        self.start_relay();
        self.serve();
    }

    pub fn signal(&mut self, name: &str) {
        if let Some(server) = self.server.take() {
            server.signal(name);
        }
    }

    pub fn url(&self) -> String {
        let url = std::fs::read_to_string(self.home.join("url")).expect("the address");
        url.trim().to_owned()
    }

    pub fn client(&self) -> Client {
        app::client(&self.url()).expect("a client")
    }

    /// The client the app itself uses.
    pub fn app_client(&self) -> Client {
        let url = match &self.relay {
            Some(relay) => self.url().replacen(&self.listen, &relay.address, 1),
            None => self.url(),
        };
        app::client(&url).expect("a client")
    }

    pub fn start_relay(&mut self) {
        self.relay = Some(Relay::start(self.listen.clone()));
    }

    pub fn file(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap_or_default()
    }

    pub fn config(&self) -> Value {
        serde_json::from_str(&self.file("home/config.json")).unwrap_or_default()
    }

    /// The lines of a session's log on disk.
    pub fn log(&self, id: &str) -> Vec<Value> {
        let mut found = Vec::new();
        find(&self.home.join("sessions"), id, &mut found);
        found
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect()
    }

    /// Whether the server is the Go one.
    pub fn go(&self) -> bool {
        self.binary.to_string_lossy().ends_with("quecto-go")
    }

    pub fn git(&self, args: &[&str]) -> String {
        let out = self.git_bytes(args);
        String::from_utf8_lossy(&out).trim_end().to_owned()
    }

    pub fn git_bytes(&self, args: &[&str]) -> Vec<u8> {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.project)
            .envs(self.env())
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }
}

fn find(dir: &Path, id: &str, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            find(&path, id, found);
        } else if path.to_string_lossy().contains(id)
            && path.extension().is_some_and(|e| e == "json")
        {
            found.push(path);
        }
    }
}
