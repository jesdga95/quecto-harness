//! Writes and loads the OS unit. The unit text is a pure function of a few
//! paths, so both formats can be checked on either platform.

use gostd::path::{dir, eval_symlinks, join};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

const LABEL: &str = "io.quecto.harness";

/// What a service-managed process gets, since it inherits almost no
/// environment and bash needs a usable PATH.
pub const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// Everything the unit text needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spec {
    pub binary: String,
    pub home: String,
    pub log_dir: String,
    pub path: String,
    /// Empty leaves the address out.
    pub listen: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub installed: bool,
    pub running: bool,
    pub unit: String,
    pub detail: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Launchd,
    Systemd,
}

/// The init system units are written for here.
pub const PLATFORM: Platform = if cfg!(target_os = "macos") {
    Platform::Launchd
} else {
    Platform::Systemd
};

impl Spec {
    /// Resolves the running binary and the paths the unit refers to.
    pub fn new(home: &str, listen: &str) -> Result<Spec, String> {
        let exe = std::env::current_exe().map_err(|_| {
            "Find the running binary: install quecto-harness somewhere permanent and run it from there"
        })?;
        let exe = exe.to_string_lossy().into_owned();
        let exe = eval_symlinks(&exe).unwrap_or(exe);
        if is_temporary(&exe) {
            return Err(format!(
                "The binary is at {exe}: install it somewhere permanent first, for example /usr/local/bin"
            ));
        }
        Ok(Spec {
            path: path_with(&dir(&exe)),
            binary: exe,
            home: home.to_string(),
            log_dir: join(&[home, "log"]),
            listen: listen.to_string(),
        })
    }

    fn args(&self) -> Vec<&str> {
        let mut out = vec![self.binary.as_str(), "--no-open"];
        if !self.listen.is_empty() {
            out.extend(["--listen", &self.listen]);
        }
        out
    }

    /// Renders the unit for an init system. user_home is the person's own
    /// home directory, which launchd does not pass on.
    pub fn text(&self, platform: Platform, user_home: &str) -> String {
        match platform {
            Platform::Launchd => self.plist(user_home),
            Platform::Systemd => self.systemd(),
        }
    }

    /// Every string is escaped, so a home directory holding an ampersand still
    /// gives a valid plist.
    fn plist(&self, user_home: &str) -> String {
        let mut args = String::new();
        for a in self.args() {
            let _ = writeln!(args, "\t\t<string>{}</string>", xml_escape(a));
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
{args}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ProcessType</key>
	<string>Background</string>
	<key>WorkingDirectory</key>
	<string>{home}</string>
	<key>StandardOutPath</key>
	<string>{out}</string>
	<key>StandardErrorPath</key>
	<string>{err}</string>
	<key>EnvironmentVariables</key>
	<dict>
		<key>HOME</key>
		<string>{user_home}</string>
		<key>PATH</key>
		<string>{path}</string>
	</dict>
</dict>
</plist>
"#,
            home = xml_escape(&self.home),
            out = xml_escape(&join(&[&self.log_dir, "harness.log"])),
            err = xml_escape(&join(&[&self.log_dir, "harness.err"])),
            user_home = xml_escape(user_home),
            path = xml_escape(&self.path),
        )
    }

    fn systemd(&self) -> String {
        let exec: Vec<String> = self.args().into_iter().map(quote_unit).collect();
        format!(
            "[Unit]
Description=quecto harness
After=network-online.target

[Service]
Type=simple
ExecStart={exec}
WorkingDirectory={home}
Environment=PATH={path}
Restart=on-failure
RestartSec=3
StandardOutput=append:{out}
StandardError=append:{err}

[Install]
WantedBy=default.target
",
            exec = exec.join(" "),
            home = self.home,
            path = self.path,
            out = join(&[&self.log_dir, "harness.log"]),
            err = join(&[&self.log_dir, "harness.err"]),
        )
    }
}

fn is_temporary(path: &str) -> bool {
    ["/tmp/", "/var/folders/", "/private/var/folders/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

fn path_with(dir: &str) -> String {
    if DEFAULT_PATH.split(':').any(|part| part == dir) {
        return DEFAULT_PATH.to_string();
    }
    format!("{dir}:{DEFAULT_PATH}")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;")
}

/// Quotes an argument as one value, so a path holding a space survives.
fn quote_unit(s: &str) -> String {
    if !s.contains([' ', '\t', '"', '\\']) {
        return s.to_string();
    }
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn user_home() -> Result<String, String> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Find your home directory: the unit has nowhere to live".to_string())
}

/// Where the unit for this platform belongs.
pub fn unit_path() -> Result<String, String> {
    let home = user_home()?;
    Ok(match PLATFORM {
        Platform::Launchd => join(&[&home, "Library/LaunchAgents", &format!("{LABEL}.plist")]),
        Platform::Systemd => join(&[&home, ".config/systemd/user/quecto-harness.service"]),
    })
}

/// The unit's path and text, without touching the filesystem.
pub fn unit_text(spec: &Spec) -> Result<(String, String), String> {
    Ok((unit_path()?, spec.text(PLATFORM, &user_home()?)))
}

/// Writes the unit and hands it to the init system.
pub fn install(spec: &Spec) -> Result<(), String> {
    let (path, body) = unit_text(spec)?;
    let folder = dir(&path);
    std::fs::create_dir_all(&folder)
        .map_err(|_| format!("Create {folder}: check the permissions on its parent"))?;
    config::write_atomic(&path, body.as_bytes(), 0o644).map_err(|e| e.to_string())?;
    match PLATFORM {
        Platform::Launchd => {
            let (domain, target) = launchd();
            // bootout first so a reinstall over a loaded agent works, and enable
            // before bootstrap because enable acts on the service identifier.
            let _ = run("launchctl", &["bootout", &target]);
            let _ = run("launchctl", &["enable", &target]);
            run("launchctl", &["bootstrap", &domain, &path])
                .map_err(|out| format!("Load the launch agent: {}", out.trim()))?;
            let _ = run("launchctl", &["kickstart", &target]);
        }
        Platform::Systemd => {
            run("systemctl", &["--user", "daemon-reload"])
                .map_err(|out| format!("Reload the user units: {}", out.trim()))?;
            run(
                "systemctl",
                &["--user", "enable", "--now", "quecto-harness"],
            )
            .map_err(|out| format!("Enable the unit: {}", out.trim()))?;
        }
    }
    Ok(())
}

/// Unloads the unit and removes it. Configuration, the token and the sessions
/// are left alone.
pub fn uninstall(home: &str) -> Result<(), String> {
    let path = unit_path()?;
    let _ = match PLATFORM {
        Platform::Launchd => run("launchctl", &["bootout", &launchd().1]),
        Platform::Systemd => run(
            "systemctl",
            &["--user", "disable", "--now", "quecto-harness"],
        ),
    };
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!(
            "Remove {path}: check the permissions on the folder"
        ));
    }
    if PLATFORM == Platform::Systemd {
        let _ = run("systemctl", &["--user", "daemon-reload"]);
    }
    let _ = std::fs::remove_file(join(&[home, "url"]));
    Ok(())
}

/// Says whether the unit is present and running.
pub fn report(home: &str) -> Result<Status, String> {
    let unit = unit_path()?;
    let mut st = Status {
        installed: Path::new(&unit).exists(),
        unit,
        ..Status::default()
    };
    match PLATFORM {
        Platform::Launchd => {
            if let Ok(out) = run("launchctl", &["print", &launchd().1]) {
                (st.running, st.detail) = parse_launchctl(&out);
            }
        }
        Platform::Systemd => {
            let out = run("systemctl", &["--user", "is-active", "quecto-harness"]);
            st.detail = out.unwrap_or_else(|out| out).trim().to_string();
            st.running = st.detail == "active";
        }
    }
    if let Ok(url) = std::fs::read(join(&[home, "url"])) {
        st.url = String::from_utf8_lossy(&url).trim().to_string();
    }
    Ok(st)
}

/// Reads a launchctl print block: a pid line means running, and the state line
/// is the detail worth showing.
pub fn parse_launchctl(out: &str) -> (bool, String) {
    let (mut running, mut detail) = (false, "");
    for line in out.split('\n').map(str::trim) {
        if line.starts_with("pid = ") {
            running = true;
            if detail.is_empty() {
                detail = line;
            }
        }
        if line.starts_with("state = ") {
            detail = line;
        }
    }
    (running, detail.to_string())
}

/// The launchd domain of this user, and the agent in it.
fn launchd() -> (String, String) {
    // SAFETY: getuid takes nothing and cannot fail.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let target = format!("{domain}/{LABEL}");
    (domain, target)
}

/// Runs a command and gives what it printed, as the error when it failed.
fn run(name: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(name)
        .args(args)
        .output()
        .map_err(|_| String::new())?;
    let printed = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    if out.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            binary: "/usr/local/bin/quecto-harness".into(),
            home: "/home/jay/.quecto-harness".into(),
            log_dir: "/home/jay/.quecto-harness/log".into(),
            path: DEFAULT_PATH.into(),
            listen: String::new(),
        }
    }

    /// Both formats, plain and with everything that needs quoting, against the
    /// text the Go server writes.
    #[test]
    fn units_match_the_reference() {
        let golden = include_str!("../testdata/units.json");
        let golden: std::collections::BTreeMap<String, String> =
            serde_json::from_str(golden).unwrap();
        let odd = Spec {
            binary: "/home/jay & co/my \"tools\"\\<x>'s/quecto-harness".into(),
            home: "/home/jay & co/.quecto-harness".into(),
            log_dir: "/home/jay & co/.quecto-harness/log".into(),
            path: "/a&b:/bin".into(),
            listen: "0.0.0.0:9000".into(),
        };
        for (name, spec) in [("plain", spec()), ("odd", odd)] {
            let plist = spec.text(Platform::Launchd, "/home/jay & co");
            assert_eq!(plist, golden[&format!("{name}_plist")]);
            assert_eq!(
                spec.text(Platform::Systemd, ""),
                golden[&format!("{name}_systemd")]
            );
        }
    }

    #[test]
    fn the_plist_is_one_launchd_reads() {
        if PLATFORM != Platform::Launchd {
            return;
        }
        let text = Spec {
            home: "/home/jay & co".into(),
            ..spec()
        }
        .plist("/h");
        let file = std::env::temp_dir().join(format!("quecto-{}.plist", std::process::id()));
        std::fs::write(&file, text).unwrap();
        let checked = run("plutil", &["-lint", file.to_str().unwrap()]);
        std::fs::remove_file(&file).unwrap();
        checked.unwrap();
    }

    #[test]
    fn path_with_prepends_the_binary_directory() {
        assert_eq!(
            path_with("/home/jay/go/bin"),
            format!("/home/jay/go/bin:{DEFAULT_PATH}")
        );
        assert_eq!(path_with("/usr/local/bin"), DEFAULT_PATH);
    }

    #[test]
    fn a_temporary_binary_is_refused() {
        assert!(is_temporary("/tmp/build123/quecto-harness"));
        assert!(is_temporary("/var/folders/x/T/quecto-harness"));
        assert!(!is_temporary("/usr/local/bin/quecto-harness"));
    }

    #[test]
    fn unit_text_matches_the_platform() {
        let (path, body) = unit_text(&spec()).unwrap();
        let (tail, head) = match PLATFORM {
            Platform::Launchd => ("Library/LaunchAgents/io.quecto.harness.plist", "<?xml"),
            Platform::Systemd => (".config/systemd/user/quecto-harness.service", "[Unit]"),
        };
        assert!(path.ends_with(tail) && body.starts_with(head));
    }

    #[test]
    fn launchctl_output_is_read() {
        let out = "io.quecto.harness = {\n\tactive count = 1\n\tstate = running\n\tpid = 4711\n}";
        assert_eq!(parse_launchctl(out), (true, "state = running".into()));
        assert_eq!(parse_launchctl("pid = 3"), (true, "pid = 3".into()));
        assert!(!parse_launchctl("could not find service").0);
    }
}
