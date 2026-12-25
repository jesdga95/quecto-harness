//! Every dock section opens in the whole window, and a menu, a toast and a
//! dialog each take the pointer over the open dock. `QUECTO_OVERLAY_SHOTS` is a
//! folder for pictures.

use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

use client::mock::{Mock, Scenario};
use gpui::{Bounds, MouseButton, Pixels, Point, point, px};
use state::{Store, dock::Section};
use testkit::headless::{self, Hidden};

struct Stage {
    app: Hidden,
    mock: Mock,
    shots: Option<PathBuf>,
}

impl Stage {
    fn settle(&mut self) {
        for _ in 0..12 {
            self.mock.advance(100);
            self.app.cx.advance_clock(Duration::from_millis(100));
            self.app.cx.run_until_parked();
            self.app.draw();
        }
    }

    fn bounds(&mut self, name: &str) -> Bounds<Pixels> {
        let all = self.app.names();
        let found = all.iter().find(|(n, _)| n == name);
        found.unwrap_or_else(|| panic!("nothing is named {name}")).1
    }

    fn click(&mut self, position: Point<Pixels>) {
        for event in headless::click(position, MouseButton::Left) {
            self.app.send(event);
            self.settle();
        }
    }

    fn shot(&mut self, name: &str) {
        self.settle();
        let file = self.shots.as_ref().map(|f| f.join(format!("{name}.png")));
        self.app.shot(file.as_deref());
    }
}

fn main() {
    let scenario = Scenario::load(&PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../client/scenarios/parity_context_normal.json"
    )))
    .expect("a readable scenario");
    let mut cx = headless::app();
    cx.update(|cx| {
        shell::init(cx).expect("the fonts and theme load");
        app::init(cx);
        theme::set_plan(cx, false);
    });
    let mut mock = None;
    let app = Hidden::open(cx, (1280.0, 860.0), |window, cx| {
        let (held, view) = app::mocked(&scenario, window, cx);
        mock = Some(held);
        view
    });
    let mut stage = Stage {
        app,
        mock: mock.expect("opened"),
        shots: std::env::var_os("QUECTO_OVERLAY_SHOTS").map(PathBuf::from),
    };
    stage.settle();
    let store = stage.app.cx.update(|cx| cx.global::<Store>().clone());

    let sections = [
        Section::Plan,
        Section::Files,
        Section::Git,
        Section::Agents,
        Section::Processes,
        Section::Context,
        Section::Attachments,
    ];
    for section in sections {
        stage.app.cx.update(|cx| {
            let dock = store.dock.read(cx);
            if !(dock.panel && dock.section == section) {
                store.toggle_section(section, cx);
            }
        });
        stage.shot(&format!("dock-{section:?}"));
        let open = stage
            .app
            .cx
            .update(|cx| (store.dock.read(cx).panel, store.dock.read(cx).section));
        assert!(open == (true, section), "{section:?} did not open");
        let dock = stage.bounds("dock.root");
        let inside = stage
            .app
            .names()
            .into_iter()
            .filter(|(n, b)| n != "dock.root" && dock.contains(&b.center()))
            .map(|(n, _)| n)
            .collect::<Vec<_>>();
        println!(
            "ok: {section:?} opens, {:?} wide, holds {inside:?}",
            dock.size.width
        );
    }

    let dock = stage.bounds("dock.root");
    let chosen = Rc::new(Cell::new(false));
    let at = dock.center();
    let choose = chosen.clone();
    stage.app.with(|w, cx| {
        let item = ui::MenuItem::new("Check", ui::Icon::Check, move |_, _| choose.set(true));
        ui::open_context_menu(at, vec![item], w, cx);
    });
    stage.shot("menu");
    stage.click(at + point(px(30.0), px(20.0)));
    assert!(
        chosen.get(),
        "the menu over the dock did not take the click"
    );
    println!("ok: a menu shows above the dock");

    stage.app.cx.update(|cx| {
        ui::toast(cx, ui::ToastKind::Error, "A toast over the dock", true);
    });
    stage.shot("toast");
    let toast = stage.bounds("toast.item:0");
    assert!(toast.intersects(&dock), "the toast is clear of the dock");
    stage.click(point(toast.right() - px(20.0), toast.top() + px(21.0)));
    let left = stage.app.names().iter().any(|(n, _)| n == "toast.item:0");
    assert!(!left, "the toast over the dock did not take the click");
    println!("ok: a toast shows above the dock");

    stage.app.cx.update(|cx| {
        store.app.update(cx, |a, cx| {
            a.settings_at = "general".into();
            cx.notify();
        });
    });
    stage.shot("dialog");
    let dialog = stage.bounds("dialog.root");
    assert!(dialog.intersects(&dock), "the dialog is clear of the dock");
    // A dock header button outside the dialog: the backdrop must swallow it.
    let corner = point(dock.right() - px(20.0), dock.top() + px(20.0));
    assert!(!dialog.contains(&corner));
    stage.click(corner);
    let (panel, section) = stage
        .app
        .cx
        .update(|cx| (store.dock.read(cx).panel, store.dock.read(cx).section));
    assert!(
        panel && section == Section::Attachments,
        "a click reached the dock under the dialog"
    );
    println!("ok: a dialog shows above the dock");
}
