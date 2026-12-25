//! A day with the app: every screen, driven with a mouse and a keyboard against
//! a real server and a scripted model. `run [part...]` runs the parts at
//! once. One part is `day <part>` with DAY_SERVER naming the server, DAY_ROOT a
//! new folder and DAY_OUT a folder for pictures.

mod agents;
mod files;
mod first;
mod git;
mod keys;
mod life;
mod mcp;
mod media;
mod plan;
mod protocols;
mod queue;
mod refused;
mod relay;
mod remote;
mod reply;
mod repo;
mod routine;
mod sessions;
mod settings;
mod stage;
mod tools;
mod world;

use stage::Stage;
use testkit::model;
use world::World;

type Part = fn(World) -> Stage;

const PARTS: &[(&str, Part)] = &[
    ("first", first::play),
    ("reply", reply::play),
    ("tools", tools::play),
    ("plan", plan::play),
    ("agents", agents::play),
    ("queue", queue::play),
    ("refused", refused::play),
    ("files", files::play),
    ("media", media::play),
    ("protocols", protocols::play),
    ("remote", remote::play),
    ("routine", routine::play),
    ("git", git::play),
    ("repo", repo::play),
    ("sessions", sessions::play),
    ("settings", settings::play),
    ("life", life::play),
    ("mcp", mcp::play),
    ("keys", keys::play),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        for (name, _) in PARTS {
            println!("{name}");
        }
        return;
    }
    let Some(root) = std::env::var_os("DAY_ROOT") else {
        println!("Skipped: DAY_ROOT is not set. Use app/crates/day/run");
        return;
    };
    let name = args.first().map(String::as_str).unwrap_or_default();
    let Some((_, play)) = PARTS.iter().find(|(n, _)| *n == name) else {
        panic!("No part is named {name:?}");
    };
    let world = World::new(std::path::Path::new(&root));
    // What the app reads from the environment has to be this part's own.
    // SAFETY: the only other thread is the model's, which reads none of these.
    unsafe {
        std::env::set_var("QUECTO_HARNESS_HOME", &world.home);
        std::env::set_var("HOME", world.root.join("user"));
        std::env::set_var("TZ", "UTC");
    }
    let mut stage = play(world);
    let failed = stage.failures.len();
    stage.quit();
    // Ends the server, which an exit would leave running.
    drop(stage);
    println!("DONE {name}: {failed} wrong");
    std::process::exit(i32::from(failed > 0));
}
