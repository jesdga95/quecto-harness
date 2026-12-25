//! Drives a server through its HTTP API against scripted model servers and
//! compares what it did with the recordings.

mod fake;
mod http;
mod mcp;
mod prove;
mod record;
mod reply;
mod run;
mod scenarios;

use prove::{Mutation, mutations};
use run::Run;
use scenarios::Scenario;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;
use tokio::runtime::{Handle, Runtime};

const USAGE: &str = "Usage:
  conformance check  [flags] [prefix...]   Compare a server with the recordings
  conformance record [flags] [prefix...]   Write the recordings from a server
  conformance prove  [flags]               Check that changed behaviour is caught

A prefix limits the run to the scenarios whose names start with it.

Flags:
  -server <binary>   Server under test, default the quecto-harness beside this program
  -golden <folder>   Recordings, default those for this system
  -out <folder>      Keep the recordings of failed scenarios
  -run <pattern>     Only scenarios whose names match
  -j <n>             Scenarios run at once, default 4
  -count <n>         Times to repeat a run";

#[derive(Clone)]
struct Options {
    mode: String,
    server: PathBuf,
    golden: PathBuf,
    out: Option<PathBuf>,
    run: String,
    jobs: usize,
    count: usize,
    prefixes: Vec<String>,
}

/// The line that names the suite a recording was made with.
fn stamp() -> String {
    let mut all = include_bytes!(concat!(env!("OUT_DIR"), "/suite")).to_vec();
    let mut replies: Vec<PathBuf> = std::fs::read_dir(scenarios::data().join("replies"))
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .collect();
    replies.sort();
    for path in replies {
        let body = std::fs::read(&path).unwrap_or_default();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        all.extend(format!("{name} {}\n", body.len()).into_bytes());
        all.extend(body);
    }
    format!("=== suite {} ===\n", &record::sha256(&all)[..16])
}

fn options(args: &[String]) -> Result<Options, String> {
    let system = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut args = args.iter();
    let mut o = Options {
        mode: args.next().cloned().unwrap_or_default(),
        server: own.with_file_name("quecto-harness"),
        golden: scenarios::data().join("golden").join(system),
        out: None,
        run: String::new(),
        jobs: 4,
        count: 1,
        prefixes: Vec::new(),
    };
    if !matches!(o.mode.as_str(), "check" | "record" | "prove") {
        return Err(USAGE.into());
    }
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix('-') else {
            o.prefixes.push(arg.clone());
            continue;
        };
        let flag = flag.trim_start_matches('-');
        if flag == "h" || flag == "help" {
            return Err(USAGE.into());
        }
        let value = args.next().ok_or(format!("Give -{flag} a value"))?;
        let number = || value.parse().map_err(|_| format!("-{flag} takes a number"));
        match flag {
            "server" => o.server = value.into(),
            "golden" => o.golden = value.into(),
            "out" => o.out = Some(value.into()),
            "run" => o.run = value.clone(),
            "j" => o.jobs = number()?,
            "count" => o.count = number()?,
            _ => return Err(format!("Unknown flag -{flag}\n{USAGE}")),
        }
    }
    o.server = std::path::absolute(&o.server).map_err(|e| e.to_string())?;
    if !o.server.is_file() {
        let path = o.server.display();
        return Err(format!(
            "No server at {path}: Build quecto-harness or give -server"
        ));
    }
    Ok(o)
}

fn selected(pattern: &str, prefixes: &[String]) -> Result<Vec<Scenario>, String> {
    let re = regex::Regex::new(pattern).map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for s in scenarios::all() {
        if !seen.insert(s.name.clone()) {
            return Err(format!("Two scenarios are named {}", s.name));
        }
        let named = prefixes.is_empty() || prefixes.iter().any(|p| s.name.starts_with(p));
        if named && re.is_match(&s.name) {
            out.push(s);
        }
    }
    if out.is_empty() {
        return Err("No scenario matches: Check the name prefix and -run".into());
    }
    Ok(out)
}

/// The failure to start the server, if there was one.
fn start_failure(errors: &[String]) -> Result<(), String> {
    let starts = [
        "start: ",
        "the server printed no address",
        "the server exited: ",
    ];
    match errors
        .iter()
        .find(|e| starts.iter().any(|p| e.starts_with(p)))
    {
        Some(e) => Err(format!("The server did not start: {}", e.trim())),
        None => Ok(()),
    }
}

/// Runs one scenario and returns its recording and what went wrong. An Err says
/// the run could not be set up, so there is nothing to compare.
fn play(
    sc: &Scenario,
    server: &Path,
    rt: &Handle,
    mutation: Option<&Mutation>,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut r = Run::new(sc, server, rt, mutation)?;
    for setup in &sc.setups {
        setup(&mut r);
    }
    r.start();
    start_failure(&r.errors())?;
    (sc.play)(&mut r);
    r.stop(libc::SIGINT);
    // A background child outlives the server for a moment.
    thread::sleep(Duration::from_millis(20));
    let got = record::transcript(&r);
    // A scenario may start the server again.
    start_failure(&r.errors())?;
    Ok((got, r.errors()))
}

#[derive(Default)]
struct Results {
    passed: usize,
    failed: usize,
    skipped: usize,
    errored: usize,
}

impl Results {
    /// Counts the outcomes, naming setup errors only when there were any.
    fn summary(&self, total: usize) -> String {
        let mut s = format!(
            "{total} scenarios, {} passed, {} differ, {} skipped",
            self.passed, self.failed, self.skipped
        );
        if self.errored > 0 {
            s += &format!(", {} setup errors", self.errored);
        }
        s
    }
}

enum Outcome {
    Passed,
    Failed(String),
    Skipped(String),
    Errored(String),
}

fn first_difference(want: &[u8], got: &[u8]) -> String {
    let a: Vec<&[u8]> = want.split(|b| *b == b'\n').collect();
    let b: Vec<&[u8]> = got.split(|b| *b == b'\n').collect();
    let mut section = &b""[..];
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or_default();
        let y = b.get(i).copied().unwrap_or_default();
        if x.starts_with(b"=== ") {
            section = x;
        }
        if x != y {
            let same = x.iter().zip(y).take_while(|(p, q)| p == q).count();
            let from = same.saturating_sub(60);
            let cut = |s: &[u8]| {
                let part = &s[from.min(s.len())..(same + 100).min(s.len())];
                String::from_utf8_lossy(part).into_owned()
            };
            let section = String::from_utf8_lossy(section);
            return format!(
                "line {} {section}\n  want: {}\n  got:  {}",
                i + 1,
                cut(x),
                cut(y)
            );
        }
    }
    "equal".into()
}

fn save(dir: Option<&Path>, name: &str, body: &[u8]) {
    if let Some(dir) = dir {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(format!("{name}.txt")), body);
    }
}

fn judge(
    sc: &Scenario,
    o: &Options,
    stamp: &str,
    rt: &Handle,
    mutation: Option<&Mutation>,
) -> Outcome {
    let name = &sc.name;
    let played = catch_unwind(AssertUnwindSafe(|| play(sc, &o.server, rt, mutation)));
    let (got, errors) = match played.unwrap_or_else(|_| Err("The runner panicked".into())) {
        Ok(played) => played,
        Err(e) => return Outcome::Errored(format!("ERROR {name}: {e}")),
    };
    let failed = |why: String| Outcome::Failed(format!("FAIL {name}: {why}"));
    if !errors.is_empty() {
        save(o.out.as_deref(), name, &got);
        return failed(errors.join("; "));
    }
    if sc.unrecorded {
        return Outcome::Passed;
    }
    let path = o.golden.join(format!("{name}.txt"));
    if o.mode == "record" {
        let written = std::fs::create_dir_all(&o.golden)
            .and_then(|()| std::fs::write(&path, [stamp.as_bytes(), &got].concat()));
        return match written {
            Ok(()) => Outcome::Passed,
            Err(e) => failed(e.to_string()),
        };
    }
    let Ok(file) = std::fs::read(&path) else {
        return failed(format!("no recording at {}", path.display()));
    };
    let Some(want) = file.strip_prefix(stamp.as_bytes()) else {
        return failed("recorded by another version of the suite: run record".into());
    };
    if want == got {
        return Outcome::Passed;
    }
    save(o.out.as_deref(), name, &got);
    Outcome::Failed(format!("DIFF {name}: {}", first_difference(want, &got)))
}

fn run_all(list: &[Scenario], o: &Options, rt: &Handle, mutation: Option<&Mutation>) -> Results {
    let results = Mutex::new(Results::default());
    let next = AtomicUsize::new(0);
    let stamp = stamp();
    let git = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok();
    thread::scope(|scope| {
        for _ in 0..o.jobs.max(1) {
            scope.spawn(|| {
                while let Some(sc) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let outcome = if sc.needs_git && !git {
                        Outcome::Skipped(format!("SKIP {}: git is not installed", sc.name))
                    } else {
                        judge(sc, o, &stamp, rt, mutation)
                    };
                    let mut r = results.lock().expect("no panic while counting");
                    let (count, line) = match outcome {
                        Outcome::Passed => (&mut r.passed, None),
                        Outcome::Failed(line) => (&mut r.failed, Some(line)),
                        Outcome::Skipped(line) => (&mut r.skipped, Some(line)),
                        Outcome::Errored(line) => (&mut r.errored, Some(line)),
                    };
                    *count += 1;
                    if let Some(line) = line {
                        println!("{line}");
                    }
                }
            });
        }
    });
    results.into_inner().expect("no panic while counting")
}

fn check(o: &Options, rt: &Handle) -> Result<u8, String> {
    let list = selected(&o.run, &o.prefixes)?;
    let (mut failed, mut errored) = (0, 0);
    for i in 0..o.count.max(1) {
        let res = run_all(&list, o, rt, None);
        if o.count > 1 {
            print!("Pass {}: ", i + 1);
        }
        println!("{}", res.summary(list.len()));
        failed += res.failed;
        errored += res.errored;
    }
    if errored > 0 {
        eprintln!("{errored} scenarios could not be set up and were not compared");
        return Ok(2);
    }
    Ok(u8::from(failed > 0))
}

/// Makes each change and checks that the recordings reject it.
fn prove(o: &Options, rt: &Handle) -> Result<u8, String> {
    if !o.prefixes.is_empty() || !o.run.is_empty() {
        return Err("prove takes no scenario names".into());
    }
    let o = Options {
        mode: "check".into(),
        ..o.clone()
    };
    // Every scenario a change is judged by has to pass unchanged, for a later
    // difference to mean anything.
    let all: Vec<&str> = mutations().iter().map(|m| m.run).collect();
    let list = selected(&all.join("|"), &[])?;
    println!("--- unchanged server ({} scenarios)", list.len());
    let res = run_all(&list, &o, rt, None);
    println!("{}", res.summary(list.len()));
    if res.failed > 0 || res.errored > 0 {
        return Err(
            "The unchanged server fails, so nothing is proved: Fix the setup or record again"
                .into(),
        );
    }
    let mut missed = 0;
    for mutation in mutations() {
        let list = selected(mutation.run, &[])?;
        println!("--- {} ({} scenarios)", mutation.name, list.len());
        let res = run_all(&list, &o, rt, Some(&mutation));
        if res.errored > 0 || mutation.applied() == 0 {
            return Err(format!(
                "\"{}\" proves nothing: It was made {} times and {} scenarios could not be set up",
                mutation.name,
                mutation.applied(),
                res.errored
            ));
        }
        let verdict = if res.failed == 0 { "MISSED" } else { "caught" };
        missed += usize::from(res.failed == 0);
        println!(
            "--- {}: {verdict}, made {} times, {} of {} differ",
            mutation.name,
            mutation.applied(),
            res.failed,
            list.len()
        );
    }
    Ok(u8::from(missed > 0))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [mode, log] = args.as_slice()
        && mode == "mcp"
    {
        return match mcp::stdio(log) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let done = options(&args).and_then(|o| {
        let rt = Runtime::new().map_err(|e| e.to_string())?;
        match o.mode.as_str() {
            "prove" => prove(&o, rt.handle()),
            _ => check(&o, rt.handle()),
        }
    });
    match done {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
