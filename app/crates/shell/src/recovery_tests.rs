use std::{os::unix::fs::PermissionsExt, time::Instant};

use gpui::TestAppContext;

use super::*;

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Lets the watcher run until `done`, on both the test clock and the real one.
fn until(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let start = Instant::now();
    while !done(cx) {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(10));
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_dead_server_is_shown_and_started_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!("quecto-recover-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // Dies the first time it is started and stays up after that.
    let script = home.join("server");
    let mark = home.join("ran");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho http://127.0.0.1:9/?token=a\n\
             if [ -e {mark} ]; then exec sleep 60; fi\n\
             touch {mark}; sleep 0.3; echo boom >&2; exit 3\n",
            mark = mark.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: no other test reads or writes these.
    unsafe {
        std::env::set_var("QUECTO_HARNESS_HOME", &home);
        std::env::set_var("QUECTO_HARNESS_SERVER", &script);
    }

    let built = Rc::new(std::cell::Cell::new(0));
    let count = built.clone();
    let shell = Shell {
        build: Rc::new(move |_, cx| {
            count.set(count.get() + 1);
            cx.new(|_| Blank).into()
        }),
        home: home.clone(),
        place: Place::default(),
    };
    let connected: Connected = Rc::default();
    cx.update(|cx| init(cx).unwrap());
    let held = connected.clone();
    let (_keep, shown) = mpsc::channel();
    cx.spawn(async move |mut cx| {
        let crashed = mpsc::channel();
        let server = connect(shell.home.clone(), crashed.0.clone(), &mut cx).await;
        *held.borrow_mut() = Some(server.unwrap());
        cx.update(|cx| shell.raise(cx));
        watch(shell, held, shown, crashed, &mut cx).await;
    })
    .detach();

    until(cx, "alert", |cx| cx.has_pending_prompt());
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(
        (title.as_str(), detail.as_str()),
        ("The server stopped", "It exited with code 3.\nboom")
    );
    let first = connected.borrow().clone().unwrap();
    cx.simulate_prompt_answer("Restart the server");
    until(cx, "new server", |_| {
        connected
            .borrow()
            .as_ref()
            .is_some_and(|s| !Arc::ptr_eq(s, &first))
    });
    cx.run_until_parked();
    assert_eq!(
        built.get(),
        2,
        "the screen is built again for the new server"
    );
    let next = connected.borrow().clone().unwrap();
    assert!(next.owned());
    next.stop();
    std::fs::remove_dir_all(home).unwrap();
}
