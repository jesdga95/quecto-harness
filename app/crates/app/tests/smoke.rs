//! Every scenario opens in the whole window, draws and closes. It runs on the
//! main thread, as the platform's text system wants. `SMOKE` picks by substring.

use std::{path::PathBuf, time::Duration};

use client::mock::Scenario;
use testkit::headless::{self, Hidden};

fn open(path: &std::path::Path) {
    let scenario = Scenario::load(path).expect("a readable scenario");
    let mut cx = headless::app();
    cx.update(|cx| {
        shell::init(cx).expect("the fonts and theme load");
        app::init(cx);
        theme::set_plan(cx, false);
    });
    let mut mock = None;
    let size = (scenario.width as f32, scenario.height as f32);
    let mut app = Hidden::open(cx, size, |window, cx| {
        let (held, view) = app::mocked(&scenario, window, cx);
        mock = Some(held);
        view
    });
    let mock = mock.expect("opened");
    for _ in 0..12 {
        mock.advance(250);
        app.cx.advance_clock(Duration::from_millis(250));
        app.cx.run_until_parked();
        app.with(|w, _| w.refresh());
    }
    app.shot(None);
    app.close();
}

fn main() {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../client/scenarios"));
    let wanted = std::env::var("SMOKE").unwrap_or_default();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the scenarios folder")
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter(|p| p.to_string_lossy().contains(&wanted))
        .collect();
    paths.sort();
    let mut failed = Vec::new();
    for path in &paths {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        if std::panic::catch_unwind(|| open(path)).is_err() {
            eprintln!("panicked: {name}");
            failed.push(name.into_owned());
        }
    }
    println!(
        "{} scenarios opened, {} panicked",
        paths.len(),
        failed.len()
    );
    assert!(failed.is_empty(), "{failed:?}");
}
