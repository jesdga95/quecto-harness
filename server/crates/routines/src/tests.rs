use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Fake {
    busy: AtomicBool,
    ran: Mutex<Vec<(String, Mode)>>,
}
impl Fake {
    fn count(&self) -> usize {
        self.ran.lock().unwrap().len()
    }
    fn set_busy(&self) {
        self.busy.store(true, Ordering::SeqCst);
    }
}
impl Runner for Fake {
    fn run_prompt(&self, _: &str, title: &str, _: &str, mode: &Mode) -> (String, Option<String>) {
        self.ran
            .lock()
            .unwrap()
            .push((title.to_owned(), mode.clone()));
        ("s".to_owned(), None)
    }
    fn running(&self, _: &str) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

/// A store in a folder of its own, on a clock the test sets.
struct Temp {
    dir: String,
    store: Store,
    clock: Arc<Mutex<Time>>,
}
impl Temp {
    fn new(now: Time) -> Temp {
        let dir = std::env::temp_dir().join(format!("routines_{}", gostd::base32_id::<10>(16)));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_str().unwrap().to_owned();
        let clock = Arc::new(Mutex::new(now));
        let read = clock.clone();
        let store = Store::with_clock(&format!("{dir}/routines.json"), move || {
            *read.lock().unwrap()
        })
        .unwrap();
        Temp { dir, store, clock }
    }
    fn at(&self, now: Time) {
        *self.clock.lock().unwrap() = now;
    }
    fn reopen(&self) -> Store {
        Store::open(&format!("{}/routines.json", self.dir)).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const fn hours(n: u64) -> Duration {
    Duration::from_secs(n * 3600)
}

fn base() -> Routine {
    Routine {
        name: "n".into(),
        prompt: "p".into(),
        repeat: DAILY.into(),
        time: "11:00".into(),
        enabled: true,
        ..Routine::default()
    }
}

/// Friday 2026-12-04 at ten, in a zone.
fn friday_in(zone: &str) -> Time {
    let r = Routine {
        repeat: ONCE.into(),
        date: "2026-12-04".into(),
        time: "10:00".into(),
        zone: zone.into(),
        ..base()
    };
    r.after(Time::from_unix(0, 0, 0)).unwrap()
}
fn friday() -> Time {
    friday_in("")
}

#[test]
fn matches_the_time_table() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        zone: String,
        repeat: String,
        time: String,
        date: String,
        day: i64,
        after: String,
        next: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Check {
        r#in: Box<serde_json::value::RawValue>,
        error: String,
    }
    #[derive(serde::Deserialize)]
    struct Table {
        next: Vec<Row>,
        check: Vec<Check>,
    }
    let table: Table = serde_json::from_str(include_str!(
        "../../../../conformance/tables/routine_times.json"
    ))
    .unwrap();
    assert!(table.next.len() >= 52 && table.check.len() >= 11);
    for row in table.next {
        let Row {
            zone,
            repeat,
            time,
            date,
            day,
            after,
            next,
        } = row;
        let r = Routine {
            zone,
            repeat,
            time,
            date,
            day,
            ..Routine::default()
        };
        let first = r.after(Time::parse(&after).unwrap());
        let got: Vec<_> = std::iter::successors(first, |at| r.after(*at))
            .take(5)
            .map(|t| t.to_string())
            .collect();
        assert_eq!(got, next, "{r:?} after {after}");
    }
    for row in table.check {
        let mut r: Routine = gostd::from_str(row.r#in.get()).unwrap();
        let compact: serde_json::Value = serde_json::from_str(row.r#in.get()).unwrap();
        assert_eq!(serde_json::to_value(&r).unwrap(), compact);
        assert_eq!(
            r.check().map_or_else(|e| e.to_string(), |()| String::new()),
            row.error,
            "{r:?}"
        );
    }
}

#[test]
fn the_next_run() {
    for (repeat, day, date, time, want) in [
        (DAILY, 0, "", "11:00", "2026-12-04T11:00"),
        (DAILY, 0, "", "09:00", "2026-12-05T09:00"),
        (WEEKDAYS, 0, "", "09:00", "2026-12-07T09:00"),
        (WEEKLY, 5, "", "09:00", "2026-12-11T09:00"),
        (ONCE, 0, "2026-12-24", "08:00", "2026-12-24T08:00"),
        (ONCE, 0, "2026-12-01", "08:00", ""),
    ] {
        let r = Routine {
            repeat: repeat.into(),
            day,
            date: date.into(),
            time: time.into(),
            ..base()
        };
        let got = r.after(friday()).map(|t| t.to_string()).unwrap_or_default();
        assert_eq!(got.get(..16).unwrap_or_default(), want, "{r:?}");
    }
}

#[test]
fn times_and_dates_are_read_strictly() {
    for (text, want) in [
        ("09:00", Some((9, 0))),
        ("9:05", Some((9, 5))),
        ("23:59", Some((23, 59))),
    ] {
        assert_eq!(schedule::clock(text), want);
    }
    for bad in [
        "", ":00", "24:00", "09:60", "9:5", "009:00", "09:000", "09:00 ", "+9:00", "09:00:00",
        "é9:00",
    ] {
        assert_eq!(schedule::clock(bad), None, "{bad}");
    }
    assert_eq!(schedule::calendar("1970-01-02"), Some(1));
    assert_eq!(schedule::calendar("2028-02-29"), Some(21_243));
    for bad in [
        "",
        "2026-02-29",
        "2026-13-01",
        "2026-1-01",
        "2026-01-1",
        "26-01-01",
        "2026-01-01-",
        "2026-00-10",
        "2026/01/01",
    ] {
        assert_eq!(schedule::calendar(bad), None, "{bad}");
    }
    let last = Routine {
        repeat: ONCE.into(),
        date: "9999-12-31".into(),
        zone: "Asia/Tokyo".into(),
        ..base()
    };
    assert!(last.after(friday()).is_some());
}

#[test]
fn what_falls_due_runs_once() {
    let t = Temp::new(friday());
    for catch_up in [true, false] {
        t.store.save(Routine { catch_up, ..base() }).unwrap();
    }
    let f = Fake::default();
    t.store.run_due(&f);
    assert_eq!(f.count(), 0);
    // Three hours late: only the one that catches up runs, and once.
    t.at(friday() + hours(4));
    t.store.run_due(&f);
    t.store.run_due(&f);
    assert_eq!(f.count(), 1);
    // A run still going is not overlapped.
    f.set_busy();
    t.at(friday() + hours(25));
    t.store.run_due(&f);
    let again = t.reopen().list();
    assert_eq!(again, t.store.list());
    let runs = &again[0].runs;
    assert!(
        f.count() == 2 && runs.len() == 2 && !runs[0].error.is_empty(),
        "{runs:?}"
    );
}

#[test]
fn only_known_modes_pass() {
    let mut r = Routine {
        mode: Mode::Full,
        ..base()
    };
    assert_eq!(r.check(), Ok(()));
    r.mode = Mode::from("other");
    assert!(r.check().is_err());
}

#[test]
fn a_due_routine_starts_as_it_stands() {
    let t = Temp::new(friday());
    for name in ["kept", "deleted", "paused", "moved", "edited", "once"] {
        let mut r = Routine {
            name: name.into(),
            mode: Mode::Full,
            ..base()
        };
        if name == "once" {
            (r.repeat, r.date) = (ONCE.into(), "2026-12-04".into());
        }
        t.store.save(r).unwrap();
    }
    t.at(friday() + hours(1));
    let due = t.store.move_on();
    assert_eq!(due.len(), 6);
    let list = t.store.list();
    t.store.delete(&list[1].id).unwrap();
    // Each edit is saved from the copy a page loaded before the run fell due.
    for r in [
        Routine {
            enabled: false,
            ..list[2].clone()
        },
        Routine {
            time: "18:00".into(),
            ..list[3].clone()
        },
        Routine {
            mode: Mode::Ask,
            ..list[4].clone()
        },
        Routine {
            enabled: false,
            ..list[5].clone()
        },
    ] {
        t.store.save(r).unwrap();
    }
    let f = Fake::default();
    t.store.start_due(due, &f);
    assert_eq!(
        *f.ran.lock().unwrap(),
        [
            ("kept".to_owned(), Mode::Full),
            ("edited".to_owned(), Mode::Ask)
        ]
    );
}

#[test]
fn a_busy_routine_starts_nothing() {
    let t = Temp::new(friday());
    let r = t.store.save(base()).unwrap();
    let f = Fake::default();
    t.at(friday() + hours(1));
    t.store.run_due(&f);
    f.set_busy();
    for day in 1..=2 {
        t.at(friday() + hours(day * 24 + 1));
        t.store.run_due(&f);
    }
    for _ in 0..store::MAX_RUNS {
        t.store.run_now(&r.id, &f).unwrap();
    }
    let runs = &t.store.list()[0].runs;
    assert!(f.count() == 1 && runs.len() == store::MAX_RUNS && !runs[0].error.is_empty());
}

#[test]
fn a_failed_write_still_holds_the_routine() {
    let t = Temp::new(friday());
    let r = t.store.save(base()).unwrap();
    // Nothing can be renamed over a directory, whoever runs the test.
    t.store.held().path = t.dir.clone();
    let f = Fake::default();
    assert!(t.store.run_now(&r.id, &f).is_err());
    f.set_busy();
    assert!(t.store.run_now(&r.id, &f).is_err());
    assert_eq!(f.count(), 1);
}

#[test]
fn turning_catch_up_off_drops_a_late_start() {
    for (after, want) in [(2, 0), (1, 1)] {
        let t = Temp::new(friday());
        let r = t
            .store
            .save(Routine {
                catch_up: true,
                ..base()
            })
            .unwrap();
        t.at(friday() + hours(after));
        let due = t.store.move_on();
        t.store
            .save(Routine {
                catch_up: false,
                ..r
            })
            .unwrap();
        let f = Fake::default();
        t.store.start_due(due, &f);
        assert_eq!(f.count(), want, "{after} hours after ten");
    }
}

#[test]
fn a_zone_error_keeps_the_busy_run() {
    let t = Temp::new(friday());
    t.store.save(base()).unwrap();
    let f = Fake::default();
    f.set_busy();
    t.at(friday() + hours(1));
    t.store.run_due(&f);
    t.store.held().list[0].zone = "Nowhere/Else".into();
    t.at(friday() + hours(25));
    t.store.run_due(&f);
    t.store.run_due(&f);
    let runs = t.store.list().remove(0).runs;
    assert!(
        f.count() == 1 && runs.len() == 2 && runs[0].error == "No time zone is named Nowhere/Else",
        "{runs:?}"
    );
    t.store.held().list[0].zone = String::new();
    t.at(friday() + hours(49));
    t.store.run_due(&f);
    assert_eq!(f.count(), 1);
}

#[test]
fn a_new_zone_drops_a_pending_start() {
    let now = friday_in("America/Bogota");
    let t = Temp::new(now);
    let r = t
        .store
        .save(Routine {
            zone: "America/Bogota".into(),
            ..base()
        })
        .unwrap();
    t.at(now + hours(1));
    let due = t.store.move_on();
    assert_eq!(due.len(), 1);
    t.store
        .save(Routine {
            zone: "Asia/Tokyo".into(),
            ..r
        })
        .unwrap();
    let f = Fake::default();
    t.store.start_due(due, &f);
    assert_eq!(f.count(), 0);
}

#[test]
fn unknown_ids_and_bad_files() {
    let t = Temp::new(friday());
    let gone = Routine {
        id: "x".into(),
        ..base()
    };
    assert_eq!(t.store.save(gone), Err(Error::NotFound));
    assert_eq!(t.store.delete("x"), Err(Error::NotFound));
    assert_eq!(t.store.run_now("x", &Fake::default()), Err(Error::NotFound));
    let path = format!("{}/routines.json", t.dir);
    for (text, routines) in [
        ("null", 0),
        ("[]", 0),
        (r#"[{"NAME":"n","runs":null,"extra":1}]"#, 1),
    ] {
        std::fs::write(&path, text).unwrap();
        assert_eq!(t.reopen().list().len(), routines, "{text}");
    }
    std::fs::write(&path, "{").unwrap();
    let error = Store::open(&path).err().unwrap().to_string();
    assert!(
        error.starts_with("Read ") && error.ends_with(": fix the JSON or delete the file"),
        "{error}"
    );
    let r = t.store.save(base()).unwrap();
    t.store.delete(&r.id).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]\n");
}

#[tokio::test]
async fn watching_starts_what_is_due_and_stops() {
    let t = Temp::new(friday());
    t.store.save(base()).unwrap();
    t.at(friday() + hours(1));
    let store = Arc::new(t.reopen_on(friday() + hours(1)));
    let (cancel, f) = (CancellationToken::new(), Arc::new(Fake::default()));
    let watch = tokio::spawn(store.watch(cancel.clone(), f.clone()));
    while f.count() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    cancel.cancel();
    watch.await.unwrap();
    assert_eq!(t.reopen().list()[0].runs[0].session, "s");
}

impl Temp {
    fn reopen_on(&self, now: Time) -> Store {
        Store::with_clock(&format!("{}/routines.json", self.dir), move || now).unwrap()
    }
}
