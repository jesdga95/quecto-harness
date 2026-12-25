//! A panic is written to `log/` in the state folder. A panic on the main thread
//! ends the app before it can draw anything, so a second process is started to
//! say so.

use std::{
    backtrace::Backtrace,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Set by the bundle script.
pub const BUILD_DATE: &str = match option_env!("QUECTO_BUILD_DATE") {
    Some(date) => date,
    None => "unreleased",
};

/// The argument that makes the app report a crash instead of starting.
pub const REPORT: &str = "--crashed";

/// `reporter` is the program told of the first panic, as
/// `reporter --crashed PID LOG`.
pub fn install(home: &Path, reporter: Option<PathBuf>) {
    let dir = home.join("log");
    let reported = AtomicBool::new(false);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log = write(&dir, &info.to_string(), &Backtrace::force_capture());
        if let Some(reporter) = &reporter
            && !reported.swap(true, Ordering::SeqCst)
        {
            let started = Command::new(reporter)
                .args([REPORT, &std::process::id().to_string()])
                .arg(&log)
                .spawn();
            if let Err(e) = started {
                eprintln!("Could not report the crash: {e}");
            }
        }
        before(info);
    }));
}

fn write(dir: &Path, what: &str, trace: &Backtrace) -> PathBuf {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("unnamed");
    let path = dir.join(format!("app-panic-{seconds}.log"));
    let written = std::fs::create_dir_all(dir).and_then(|_| {
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(
            file,
            "Quecto Harness {VERSION} (built {BUILD_DATE})\nThread {name}: {what}\n{trace}"
        )
    });
    if let Err(e) = written {
        eprintln!("Could not write {}: {e}", path.display());
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_leaves_a_log() {
        let home = std::env::temp_dir().join(format!("quecto-crash-{}", std::process::id()));
        install(&home, None);
        let _ = std::thread::spawn(|| panic!("a test panic")).join();
        let _ = std::panic::take_hook();
        let log = std::fs::read_dir(home.join("log")).unwrap().next().unwrap();
        let text = std::fs::read_to_string(log.unwrap().path()).unwrap();
        assert!(text.contains("a test panic"), "{text}");
        std::fs::remove_dir_all(home).unwrap();
    }
}
