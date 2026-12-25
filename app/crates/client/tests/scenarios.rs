//! Every scenario loads, and what it seeds reads through the client.

use client::mock::{Mock, Scenario};
use futures::executor::block_on;
use std::path::Path;

#[test]
fn every_scenario_reads() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios");
    let mut bad = Vec::new();
    let mut read = 0;
    let mut sessions = 0;
    for entry in std::fs::read_dir(folder).expect("the scenarios folder") {
        let path = entry.expect("a folder entry").path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let scenario = match Scenario::load(&path) {
            Ok(s) => s,
            Err(e) => {
                bad.push(format!("{e:#}"));
                continue;
            }
        };
        read += 1;
        let (_mock, client) = Mock::open(&scenario);
        for key in scenario.seed.routes.keys() {
            let Some(rest) = key.strip_prefix("GET /api/sessions/") else {
                continue;
            };
            if rest.contains(['/', '?'])
                || scenario.seed.routes[key].status.is_some_and(|s| s != 200)
                || scenario.seed.routes[key].hang
            {
                continue;
            }
            if scenario.seed.routes[key].delay_ms > 0 {
                continue;
            }
            match block_on(client.get_session(rest)) {
                Ok(t) => {
                    sessions += 1;
                    let entries = scenario.seed.routes[key]
                        .body
                        .as_ref()
                        .and_then(|b| b.get("entries")?.as_array().map(Vec::len))
                        .unwrap_or(0);
                    if entries > 0 && t.items.is_empty() {
                        bad.push(format!("{}: {entries} entries drew no rows", scenario.name));
                    }
                }
                Err(e) => bad.push(format!("{}: {}", scenario.name, e.message)),
            }
        }
    }
    println!("Read {read} scenarios and {sessions} sessions");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
