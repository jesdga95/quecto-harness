//! Quecto Harness.
//!
//!   quecto-harness-app                    Against the server on this Mac
//!   quecto-harness-app --scenario NAME    Against a scripted mock server, debug builds
//!   quecto-harness-app --version

use std::rc::Rc;
#[cfg(debug_assertions)]
use std::{cell::RefCell, path::PathBuf, time::Duration};

#[cfg(debug_assertions)]
use client::mock::{Mock, Scenario};
use gpui::{App, Window};
use shell::crash::{BUILD_DATE, VERSION};

/// A scenario by path, or by name among the ones beside the client's source.
#[cfg(debug_assertions)]
fn scenario(name: &str) -> anyhow::Result<Scenario> {
    let path = PathBuf::from(name);
    let path = if path.is_file() {
        path
    } else {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../client/scenarios"))
            .join(format!("{name}.json"))
    };
    Scenario::load(&path)
}

/// Prints when the open conversation first has rows, for measuring launch.
fn time_conversation(store: &state::Store, cx: &mut App) {
    if std::env::var_os("QUECTO_HARNESS_TIMING").is_none() {
        return;
    }
    let mut printed = false;
    cx.observe(&store.session, move |session, cx| {
        let rows = session.read(cx).items.len();
        if rows > 0 && !printed {
            printed = true;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            println!("conversation {now} rows {rows}");
        }
    })
    .detach();
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version"] => {
            println!("Quecto Harness {VERSION} (built {BUILD_DATE})");
            Ok(())
        }
        [shell::crash::REPORT, pid, log] => shell::report_crash(pid.parse()?, log),
        #[cfg(debug_assertions)]
        ["--scenario", name] => {
            let scenario = scenario(name)?;
            // The clock runs on for as long as the window that reads it.
            let driven: Rc<RefCell<Option<Mock>>> = Rc::default();
            shell::run_offline(Rc::new(move |window: &mut Window, cx: &mut App| {
                app::init(cx);
                let (mock, view) = app::mocked(&scenario, window, cx);
                if driven.borrow_mut().replace(mock).is_none() {
                    let driven = driven.clone();
                    cx.spawn(async move |cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(16))
                                .await;
                            if let Some(mock) = driven.borrow().as_ref() {
                                mock.advance(16);
                            }
                        }
                    })
                    .detach();
                }
                view
            }))
        }
        [] => shell::run(Rc::new(|server, window: &mut Window, cx: &mut App| {
            app::init(cx);
            match app::client(&server.url) {
                Ok(client) => {
                    let prefs = shell::server::home().join("app.json");
                    let store = state::Store::new(client, Some(prefs), cx);
                    time_conversation(&store, cx);
                    app::assemble(store, window, cx).into()
                }
                Err(e) => {
                    eprintln!("The server's address cannot be used: {e:#}");
                    std::process::exit(1);
                }
            }
        })),
        _ => anyhow::bail!("Run with no argument or --version"),
    }
}
