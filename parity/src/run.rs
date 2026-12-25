//! The command line of a screen crate's parity example.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::screen::{Fixture, Screen};

/// The fixtures of `fixtures.json` that have a scenario, with it read in.
pub(crate) fn fixtures() -> Result<Vec<Fixture>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let read = |path: PathBuf| -> Result<Value> {
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
    };
    let list = read(root.join("fixtures.json"))?;
    let mut out = vec![];
    for f in list.as_array().context("fixtures.json must hold a list")? {
        if f.get("pending").is_some() {
            continue;
        }
        let text = |key: &str| {
            f.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let file = root
            .join("../app/crates/client/scenarios")
            .join(format!("{}.json", text("scenario")));
        let mut scenario = read(file.clone())?;
        if let (Some(base), Some(set)) = (
            scenario.as_object_mut(),
            f.get("set").and_then(Value::as_object),
        ) {
            base.extend(set.clone());
        }
        out.push(Fixture {
            name: text("name"),
            group: text("group"),
            state: text("state"),
            width: f.get("width").and_then(Value::as_f64).unwrap_or(1280.0) as f32,
            height: f.get("height").and_then(Value::as_f64).unwrap_or(860.0) as f32,
            scheme: text("scheme"),
            mode: text("mode"),
            animation_ms: scenario.get("animation_ms").and_then(Value::as_u64),
            path: file,
            scenario,
        });
    }
    Ok(out)
}

/// `capture [name or prefix* ...]` captures and compares; `scroll [name ...]`
/// runs the scroll test.
pub fn main(screens: Vec<Box<dyn Screen>>) -> Result<()> {
    // The reference draws its clock times in UTC.
    // SAFETY: a screen's main calls this before it starts a thread.
    unsafe { std::env::set_var("TZ", "UTC") };
    let mut args = std::env::args().skip(1);
    let verb = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let pass = match verb.as_str() {
        "capture" => capture(screens, &rest)?,
        "scroll" => crate::scroll::run(screens, &rest)?,
        _ => bail!("Say capture or scroll, then fixture names or prefix*"),
    };
    if !pass {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(feature = "capture")]
fn capture(screens: Vec<Box<dyn Screen>>, wanted: &[String]) -> Result<bool> {
    let out = crate::out();
    let (reference, candidate) = (out.join("ref"), out.join("gpui"));
    std::fs::create_dir_all(&candidate)?;
    let all = fixtures()?;
    let chosen: Vec<(&Fixture, &dyn Screen)> = all
        .iter()
        .filter(|f| crate::named(wanted, &f.name) && (f.group != "scroll" || !wanted.is_empty()))
        .filter_map(|f| {
            let screen = screens
                .iter()
                .find(|s| crate::named(&s.fixtures(), &f.name))?;
            Some((f, screen.as_ref()))
        })
        .collect();
    let taken: Vec<String>;
    let mut all_captured = true;
    if let Some(name) = std::env::var_os(ONE) {
        let (fixture, screen) = chosen
            .iter()
            .find(|c| *c.0.name == *name)
            .context("No such fixture here")?;
        if let Err(error) = crate::capture::take(*screen, fixture, &candidate) {
            println!("Fail {}: {error:#}", fixture.name);
            std::process::exit(1);
        }
        return Ok(true);
    } else {
        let names: Vec<&str> = chosen.iter().map(|c| c.0.name.as_str()).collect();
        let failed = each_in_its_own_process(&names)?;
        all_captured &= failed.is_empty();
        taken = names
            .iter()
            .filter(|n| !failed.contains(n))
            .map(|n| n.to_string())
            .collect();
    }
    if taken.is_empty() {
        bail!("No screen here captures any of those fixtures");
    }
    let pass = crate::compare::folders(&reference, &candidate, &out.join("report"), &taken)?;
    Ok(pass && all_captured)
}

/// Set, to the fixture's name, on a process that captures that one only.
#[cfg(feature = "capture")]
const ONE: &str = "PARITY_ONE";

/// A renderer used for one fixture does not settle reliably for the next, so
/// each has a process. Four run at a time. Returns the ones that failed.
#[cfg(feature = "capture")]
fn each_in_its_own_process<'a>(names: &[&'a str]) -> Result<Vec<&'a str>> {
    let exe = std::env::current_exe()?;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(name) =
                    names.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let status = std::process::Command::new(&exe)
                        .args(["capture", name])
                        .env(ONE, name)
                        .status();
                    if !status.is_ok_and(|s| s.success())
                        && let Ok(mut failed) = failed.lock()
                    {
                        failed.push(*name);
                    }
                }
            });
        }
    });
    Ok(failed.into_inner().unwrap_or_default())
}

#[cfg(not(feature = "capture"))]
fn capture(_: Vec<Box<dyn Screen>>, _: &[String]) -> Result<bool> {
    bail!("Build with --features parity/capture to capture")
}
