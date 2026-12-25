use super::*;
use crate::args::{field_error, read};
use crate::bytes::Lines;
use crate::truncate::{Collected, SPILL_CAP};
use protocol::AttachmentKind;
use search::{Error, Query, Results, Searching};
use serde_json::json;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Mutex;
use std::time::Instant;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// A project with a file, a folder and links in and out of it.
fn project() -> (TempDir, Runner) {
    let dir = tempfile::tempdir().unwrap();
    let r = fill(dir.path().to_str().unwrap());
    (dir, r)
}

fn fill(base: &str) -> Runner {
    fs::create_dir(format!("{base}/sub")).unwrap();
    fs::write(format!("{base}/file.txt"), "one\ntwo\nthree\n").unwrap();
    symlink(format!("{base}/sub"), format!("{base}/link_in")).unwrap();
    symlink("/etc", format!("{base}/link_out")).unwrap();
    symlink("/etc", format!("{base}/sub/link_out")).unwrap();
    let cfg = Config {
        command_timeout: Duration::from_secs(5),
        shell: "/bin/sh".into(),
        ..Config::default()
    };
    Runner::new(base, &cfg).unwrap()
}

fn never() -> CancellationToken {
    CancellationToken::new()
}

fn meta(o: &Outcome, name: &str) -> Value {
    o.meta
        .as_ref()
        .and_then(|m| m.get(name))
        .cloned()
        .unwrap_or_default()
}

#[track_caller]
fn refused<T: std::fmt::Debug>(r: Result<T, String>, says: &str) {
    let e = r.unwrap_err();
    assert!(e.contains(says), "{e:?} does not say {says:?}");
}

#[test]
fn the_path_guard_works_under_a_linked_root() {
    let linked = tempfile::tempdir_in("/tmp").unwrap();
    let (_dir, r) = project();
    for r in [r, fill(linked.path().to_str().unwrap())] {
        for (arg, outside) in [
            ("file.txt", false),
            ("sub/deep/new.txt", false),
            ("./file.txt", false),
            ("../outside.txt", true),
            ("sub/../../outside.txt", true),
            ("/etc/passwd", true),
            ("link_in/x.txt", false),
            ("link_out/passwd", true),
            ("sub/link_out/passwd", true),
        ] {
            assert_eq!(r.outside(arg), outside, "{arg}");
            let got = r.resolve(arg).unwrap();
            assert_eq!(got.starts_with(&r.root), !outside, "{arg} is {got}");
        }
        refused(r.resolve(""), "path is empty");
        refused(r.resolve("a\0b"), "null byte");
        refused(r.read_file(r#"{"path":"."}"#), "directory");
        refused(r.write_file(r#"{"path":".","content":"x"}"#), "directory");
    }
}

#[tokio::test]
async fn no_tool_reaches_the_state_folder() {
    let (dir, mut r) = project();
    let base = dir.path().to_str().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "needle outside\n").unwrap();
    symlink(
        outside.path().join("secret.txt"),
        format!("{base}/link.txt"),
    )
    .unwrap();
    fs::write(format!("{base}/inside.txt"), "needle inside\n").unwrap();
    let state = format!("{base}/.quecto-harness");
    fs::create_dir(&state).unwrap();
    fs::write(format!("{state}/token"), "needle token\n").unwrap();
    r.hide(&state);

    let out = r.find(&never(), r#"{"text":"needle"}"#).unwrap().output;
    assert!(
        out.contains("inside.txt") && !out.contains("outside") && !out.contains("token"),
        "{out}"
    );

    let mut spellings = vec![
        ".quecto-harness".to_owned(),
        "sub/../.quecto-harness".to_owned(),
    ];
    symlink(&state, format!("{base}/other")).unwrap();
    spellings.push("other".to_owned());
    if cfg!(target_os = "macos") {
        spellings.push(".QUECTO-HARNESS".to_owned());
        spellings.push(format!("{}/.Quecto-Harness", r.root.to_uppercase()));
    }
    for at in spellings {
        let token = json!({"path": format!("{at}/token")}).to_string();
        let says = "path is in the harness state folder, which no tool reaches";
        refused(r.read_file(&token), says);
        refused(r.read_image(&token), says);
        let write = json!({"path": format!("{at}/token"), "content": "x"}).to_string();
        refused(r.write_file(&write), says);
        let new = json!({"path": format!("{at}/new"), "content": "x"}).to_string();
        refused(r.write_file(&new), says);
        let edit =
            json!({"path": format!("{at}/token"), "old_string": "needle", "new_string": "x"});
        refused(r.replace_in_file(&edit.to_string()), says);
        for path in [at.clone(), format!("{at}/token")] {
            let grep = json!({"path": path, "text": "needle"}).to_string();
            refused(r.find(&never(), &grep), says);
        }
        assert!(!r.outside(&at));
    }
    assert_eq!(
        fs::read_to_string(format!("{state}/token")).unwrap(),
        "needle token\n"
    );
}

#[test]
fn a_long_read_says_what_it_left_out() {
    let (dir, mut r) = project();
    let long = "m".repeat(3 << 20);
    fs::write(
        dir.path().join("early.txt"),
        format!("{}{long}\nafter\n", "short\n".repeat(10)),
    )
    .unwrap();
    let out = r.read_file(r#"{"path":"early.txt"}"#).unwrap().output;
    assert!(out.contains("more bytes on this line") && out.contains("\tafter\n"));
    assert!(out.len() < 4 * r.read_limit);

    let page: String = (1..=400).map(|i| format!("line {i}\n")).collect();
    fs::write(
        dir.path().join("late.txt"),
        format!("{page}{long}\n{}", "tail\n".repeat(50)),
    )
    .unwrap();
    let got = r.read_file(r#"{"path":"late.txt"}"#).unwrap();
    assert!(got.truncated && got.output.ends_with("... 51 more lines, use offset 401\n"));
    let got = r
        .read_file(r#"{"path":"late.txt","offset":402,"limit":2}"#)
        .unwrap();
    assert!(got.output.starts_with("   402\ttail\n"));

    r.read_limit = 200;
    fs::write(dir.path().join("wide.txt"), "a line of text\n".repeat(200)).unwrap();
    let got = r.read_file(r#"{"path":"wide.txt"}"#).unwrap();
    assert!(
        got.truncated && got.output.contains("... stopped at 0 KB, use offset 11\n"),
        "{}",
        got.output
    );

    let huge = fs::File::create(dir.path().join("huge")).unwrap();
    huge.set_len(65 << 20).unwrap();
    refused(
        r.read_file(r#"{"path":"huge"}"#),
        "huge is 65 MB, too large to read: use bash with sed -n",
    );
    refused(
        r.replace_in_file(r#"{"path":"huge","old_string":"a","new_string":"b"}"#),
        "huge is 65 MB, too large to edit",
    );
    huge.set_len(7 << 20).unwrap();
    refused(
        r.read_image(r#"{"path":"huge"}"#),
        "huge is 7 MB, the limit is 6 MB",
    );
}

/// A line that crosses the buffer is whole, wherever its ending falls.
#[test]
fn lines_cross_the_buffer() {
    for n in [65_534, 65_535, 65_536, 65_537, 131_072] {
        let text = format!("{}\nb\r\n\nlast", "a".repeat(n));
        let mut lines = Lines::new(text.as_bytes());
        assert_eq!(lines.peek(8).unwrap(), b"aaaaaaaa");
        let first = lines.next(1 << 20).unwrap().unwrap();
        assert_eq!((first.text.len(), first.over), (n, 0));
        for want in ["b", "", "last"] {
            assert_eq!(lines.next(100).unwrap().unwrap().text, want.as_bytes());
        }
        assert!(lines.next(100).unwrap().is_none());
        let clipped = Lines::new(text.as_bytes())
            .next(10)
            .unwrap()
            .map(|l| (l.text.len(), l.over));
        assert_eq!(clipped, Some((10, n - 10)));
    }
}

#[test]
fn a_write_keeps_the_mode_and_lands_outside_when_asked() {
    let (dir, mut r) = project();
    let target = dir.path().join("exec.sh");
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    let mode = || fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    let got = r
        .write_file(r#"{"path":"exec.sh","content":"new"}"#)
        .unwrap();
    assert_eq!(got.output, "replaced exec.sh (3 bytes, 1 lines)");
    assert_eq!(
        (meta(&got, "added"), meta(&got, "removed")),
        (json!(1), json!(1))
    );
    r.replace_in_file(r#"{"path":"exec.sh","old_string":"new","new_string":"newer"}"#)
        .unwrap();
    assert_eq!(mode(), 0o755);
    assert!(
        r.write_file(r#"{"path":"link_out/x","content":"x"}"#)
            .is_err()
    );

    let other = tempfile::tempdir().unwrap();
    let at = |p: &str| other.path().join(p).to_str().unwrap().to_owned();
    r.spill_to(&at("spill"));
    let raw = json!({"path": at("out/file.txt"), "content": "one\n"}).to_string();
    r.write_file(&raw).unwrap();
    assert_eq!(fs::read_to_string(at("out/file.txt")).unwrap(), "one\n");
    assert!(r.outside(&at("out/file.txt")) && !r.outside(&at("spill/x.txt")));
}

#[test]
fn a_file_past_the_snapshot_limit_is_edited() {
    let (dir, r) = project();
    let big = "filler line\n".repeat((2 << 20) / 12 + 10) + "needle\n";
    fs::write(dir.path().join("big.txt"), &big).unwrap();
    let got = r
        .replace_in_file(r#"{"path":"big.txt","old_string":"needle","new_string":"found"}"#)
        .unwrap();
    assert_eq!(got.meta, None);
    assert!(
        fs::read_to_string(dir.path().join("big.txt"))
            .unwrap()
            .ends_with("line\nfound\n")
    );
}

#[test]
fn a_list_of_edits_lands_in_order() {
    let (dir, r) = project();
    let at = dir.path().join("a.go");
    fs::write(&at, "one\ntwo\nthree\nfour\n").unwrap();
    let raw = r#"{"path":"a.go","edits":[
        {"old_string":"one","new_string":"ONE"},
        {"old_string":"missing","new_string":"x"},
        {"old_string":"ONE\ntwo","new_string":"ONE\nTWO"},
        {"old_string":"four","new_string":"four"}]}"#;
    let out = r.replace_in_file(raw).unwrap().output;
    assert!(
        out.contains("edited a.go: 2 of 4 replacements applied"),
        "{out}"
    );
    assert!(
        out.contains("not applied:\n2: old_string is not in a.go"),
        "{out}"
    );
    assert_eq!(fs::read_to_string(&at).unwrap(), "ONE\nTWO\nthree\nfour\n");

    fs::write(&at, "a\r\nb\r\nc\r\n").unwrap();
    let raw = r#"{"path":"a.go","edits":[{"old_string":"a\nb","new_string":"A\nB"},{"old_string":"c","new_string":"C\nD"}]}"#;
    r.replace_in_file(raw).unwrap();
    assert_eq!(fs::read_to_string(&at).unwrap(), "A\r\nB\r\nC\r\nD\r\n");

    // Bytes that are not text are kept as they were.
    let mut latin = b"plain text here\n".repeat(20);
    latin.extend(b"caf\xe9 x\n");
    fs::write(&at, &latin).unwrap();
    r.replace_in_file(r#"{"path":"a.go","old_string":" x","new_string":" y"}"#)
        .unwrap();
    assert!(fs::read(&at).unwrap().ends_with(b"caf\xe9 y\n"));
}

#[test]
fn a_write_needs_a_fresh_read() {
    let (dir, mut r) = project();
    r.seen = Some(Arc::default());
    let at = dir.path().join("file.txt");
    fs::write(&at, "one\n").unwrap();
    let edit = r#"{"path":"file.txt","old_string":"one","new_string":"two"}"#;
    refused(
        r.replace_in_file(edit),
        "file.txt has not been read in this session",
    );
    refused(
        r.write_file(r#"{"path":"file.txt","content":"x"}"#),
        "has not been read",
    );
    r.read_file(r#"{"path":"file.txt"}"#).unwrap();
    r.replace_in_file(edit).unwrap();
    r.clone()
        .replace_in_file(r#"{"path":"file.txt","old_string":"two","new_string":"three"}"#)
        .unwrap();
    fs::write(&at, "changed elsewhere, longer\n").unwrap();
    refused(
        r.replace_in_file(r#"{"path":"file.txt","old_string":"changed","new_string":"x"}"#),
        "changed since it was last read",
    );
    r.write_file(r#"{"path":"new.txt","content":"x"}"#).unwrap();
}

#[test]
fn a_printed_file_counts_as_read() {
    let (dir, mut r) = project();
    r.seen = Some(Arc::default());
    for name in ["a.go", "b.go", "c.go", "d.go"] {
        fs::write(dir.path().join(name), "x\n").unwrap();
    }
    r.note_shell_reads(r#"cd sub; sed -n '1,20p' a.go | grep x && head -n 5 "b.go"; ls c.go"#);
    let edit = |name| {
        r.replace_in_file(&json!({"path": name, "old_string": "x", "new_string": "y"}).to_string())
    };
    assert!(edit("a.go").is_ok() && edit("b.go").is_ok());
    refused(edit("c.go"), "has not been read");
    refused(edit("d.go"), "has not been read");
}

#[test]
fn a_search_can_be_stopped() {
    let (_dir, r) = project();
    let cancel = never();
    cancel.cancel();
    assert_eq!(
        r.find(&cancel, r#"{"text":"one"}"#).unwrap().output,
        "stopped"
    );
}

#[test]
fn a_field_in_a_list_is_named_by_its_path() {
    args! {
        pub struct Question("agent.question") { pub multi: bool => "multi_select", }
        pub struct Ask("agent.ask") { pub questions: Vec<Question> => "questions", }
    }
    let raw = r#"{"questions":[{"multi_select":true},{"multi_select":"True"}]}"#;
    let (_, failure) = read::<Ask>(raw, false);
    assert_eq!(
        field_error(raw, &failure.unwrap()).unwrap(),
        r#"questions.multi_select got string "True", expected JSON boolean true or false"#
    );
    let (got, failure) = read::<Ask>(
        r#"{"questions":[{"multi_select":true,"k<":1}],"z":2}"#,
        true,
    );
    assert!(got.questions[0].multi);
    assert_eq!(failure.unwrap().to_string(), r#"json: unknown field "k<""#);
}

#[tokio::test]
async fn a_refused_command_does_not_run() {
    let (dir, r) = project();
    let raw = r#"{"command":"touch ran","background":"True"}"#;
    let e = r.run_shell(&never(), raw).await.unwrap_err();
    assert_eq!(
        e,
        r#"bash: background got string "True", expected JSON boolean true or false"#
    );
    assert!(!r.shell_background(raw) && !dir.path().join("ran").exists());
    r.run_shell(&never(), r#"{"command":"touch ran","background":true}"#)
        .await
        .unwrap();
    assert!(dir.path().join("ran").exists());

    let mut r = r.clone();
    r.shell = "/no/such/sh".into();
    let e = r
        .run_shell(&never(), r#"{"command":"true"}"#)
        .await
        .unwrap_err();
    assert_eq!(e, "bash: fork/exec /no/such/sh: no such file or directory");
    r.shell = "no_such_sh".into();
    let e = r
        .run_shell(&never(), r#"{"command":"true"}"#)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        "bash: exec: \"no_such_sh\": executable file not found in $PATH"
    );
}

#[tokio::test]
async fn a_timeout_kills_the_group() {
    let (dir, r) = project();
    let marker = dir.path().join("marker");
    let command = format!(
        "sh -c 'sleep 3; echo late > {}' & sleep 30",
        marker.display()
    );
    let started = Instant::now();
    let got = r
        .run_shell(
            &never(),
            &json!({"command": command, "timeout_s": 1}).to_string(),
        )
        .await;
    assert!(got.unwrap().output.contains("timed out after 1s"));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!marker.exists());
}

#[tokio::test]
async fn a_cancelled_command_reports_no_exit_code() {
    let (_dir, r) = project();
    let cancel = never();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        stop.cancel();
    });
    let got = r
        .run_shell(&cancel, r#"{"command":"echo a; sleep 30"}"#)
        .await
        .unwrap();
    assert_eq!((got.exit_code, got.output.as_str()), (None, "a\n\nstopped"));
}

/// A stop from a thread the runtime does not know still ends the group.
#[tokio::test]
async fn a_command_is_stopped_from_outside_the_runtime() {
    let (_dir, r) = project();
    let args = RunShellArgs {
        command: "trap '' TERM; echo up; while :; do sleep 1; done".into(),
        ..RunShellArgs::default()
    };
    let p = r.watch_shell(&never(), &args, None).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::thread::scope(|scope| scope.spawn(|| p.stop().unwrap()).join().unwrap());
    let exit = tokio::time::timeout(Duration::from_secs(10), p.wait()).await;
    assert_eq!(exit.expect("the command ended").signal, Some(9));
}

/// A group that ignores SIGTERM is killed two seconds later, and what it left
/// holding the pipe is not waited on.
#[tokio::test]
async fn a_stubborn_command_is_killed() {
    let (_dir, r) = project();
    let args = RunShellArgs {
        command: "trap '' TERM; echo up; while :; do sleep 1; done".into(),
        ..RunShellArgs::default()
    };
    let p = r.watch_shell(&never(), &args, None).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(p.output(100).0, "up\n");
    let started = Instant::now();
    p.stop_because("stopped by the user").unwrap();
    let mut exit = p.wait().await;
    assert!(
        (1900..4500).contains(&started.elapsed().as_millis()),
        "{:?}",
        started.elapsed()
    );
    assert_eq!((exit.code, exit.signal, exit.stopped), (-1, Some(9), false));
    assert!(
        p.result(100, exit)
            .output
            .ends_with("exit code: killed by signal killed")
    );
    exit.stopped = true;
    assert_eq!(p.result(100, exit).output, "up\n\nstopped by the user");
    // Whoever adopts what the shell left behind takes a moment to reap it.
    while unsafe { libc::kill(-p.pid(), 0) } == 0 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the group is still there"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_background_command_keeps_its_output() {
    let (dir, mut r) = project();
    r.spill_to(dir.path().join("spill").to_str().unwrap());
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = lines.clone();
    let args = RunShellArgs {
        command: "echo a; sleep 6; printf 'b\\r\\nc'".into(),
        timeout_s: Some(1),
        ..RunShellArgs::default()
    };
    let on_line = Box::new(move |l: &str| seen.lock().unwrap().push(l.to_owned()));
    let p = r.spawn_shell(&never(), &args, Some(on_line)).unwrap();
    assert!(p.pid() > 0);
    // A waiter that goes away leaves the command running.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), p.wait())
            .await
            .is_err()
    );
    let exit = p.wait().await;
    assert_eq!((exit.code, exit.timed_out), (0, false));
    assert_eq!(*lines.lock().unwrap(), ["a", "b", "c"]);
    let path = p.spill_path().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "a\nb\r\nc");
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let want =
        format!("the whole output, 6 bytes, is saved to {path}: read it with offset and limit");
    assert!(p.result(100, exit).output.contains(&want));
}

#[tokio::test]
async fn a_line_of_megabytes_is_drained() {
    const SIZE: usize = 3_000_000;
    let (dir, mut r) = project();
    r.spill_to(dir.path().join("spill").to_str().unwrap());
    let command = format!("head -c {SIZE} /dev/zero | tr '\\0' a; echo; echo end");
    let got = Arc::new(Mutex::new((0, 0)));
    let seen = got.clone();
    let on_line = Box::new(move |l: &str| {
        assert!(l.len() <= shell::MAX_LINE);
        let mut seen = seen.lock().unwrap();
        *seen = (seen.0 + l.len(), seen.1 + 1);
    });
    let args = RunShellArgs {
        command,
        ..RunShellArgs::default()
    };
    let p = r.spawn_shell(&never(), &args, Some(on_line)).unwrap();
    assert_eq!(p.wait().await.code, 0);
    assert_eq!(p.total(), SIZE + 5);
    assert_eq!(
        *got.lock().unwrap(),
        (SIZE + 3, SIZE.div_ceil(shell::MAX_LINE) + 1)
    );
    assert_eq!(
        fs::metadata(p.spill_path().unwrap()).unwrap().len(),
        SIZE as u64 + 5
    );
}

#[tokio::test]
async fn cut_output_is_saved_and_can_be_read() {
    let (_dir, mut r) = project();
    let state = tempfile::tempdir().unwrap();
    let state = state.path().to_str().unwrap();
    r.output_limit = 1024;
    r.hide(state);
    r.spill_to(&format!("{state}/sessions/s.files/spill"));
    fs::write(format!("{state}/token"), "secret\n").unwrap();
    let got = r
        .run_shell(&never(), r#"{"command":"seq 1 5000"}"#)
        .await
        .unwrap();
    assert!(got.truncated);
    let path = got
        .output
        .split("saved to ")
        .nth(1)
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 5000);
    let got = r
        .read_file(&json!({"path": path, "offset": 2500, "limit": 1}).to_string())
        .unwrap();
    assert!(got.output.starts_with("  2500\t2500\n"));
    let got = r
        .find(&never(), &json!({"path": path, "text": "4321"}).to_string())
        .unwrap();
    assert!(got.output.contains(":4321: 4321\n"), "{}", got.output);
    // The folder itself, which lies in the hidden one, can be searched too.
    let got = r
        .find(
            &never(),
            &json!({"path": r.spill, "text": "4321"}).to_string(),
        )
        .unwrap();
    assert!(got.output.contains(":4321: 4321\n"), "{}", got.output);
    refused(
        r.read_file(&json!({"path": format!("{state}/token")}).to_string()),
        "state folder",
    );

    let got = r
        .run_shell(&never(), r#"{"command":"echo short"}"#)
        .await
        .unwrap();
    assert!(!got.output.contains("saved to"));
    assert_eq!(fs::read_dir(&r.spill).unwrap().count(), 1);
}

#[test]
fn a_flood_is_counted_to_the_byte() {
    for lines in [30, 100_000] {
        let mut kept = Collected::new(4096, None);
        let line = "y".repeat(999) + "\n";
        for _ in 0..lines {
            kept.push(line.as_bytes());
        }
        let (out, cut) = kept.render(4096);
        assert!(cut);
        let (head, rest) = out.split_once("\n... ").unwrap();
        let (omitted, tail) = rest.split_once(" bytes omitted ...\n").unwrap();
        assert_eq!(
            head.len() + tail.len() + omitted.parse::<usize>().unwrap(),
            lines * 1000
        );
    }
    let file = tempfile::tempfile().unwrap();
    let mut kept = Collected::new(100, Some(file.try_clone().unwrap()));
    for _ in 0..17 {
        kept.push(&vec![b'a'; 1 << 20]);
    }
    assert_eq!((kept.total, kept.spilled), (17 << 20, SPILL_CAP));
    assert_eq!(file.metadata().unwrap().len(), SPILL_CAP as u64);
}

#[test]
fn a_timeout_is_held_between_its_bounds() {
    let (_dir, r) = project();
    assert_eq!(r.max_timeout, Duration::from_secs(600));
    for (raw, want) in [
        (r#"{"command":"true"}"#, 5),
        (r#"{"command":"true","timeout_s":60}"#, 60),
        (r#"{"command":"true","timeout_s":100000}"#, 600),
        (r#"{"command":"true","timeout_s":9223372036854775807}"#, 600),
        (r#"{"command":"true","timeout_s":0}"#, 1),
        (r#"{"command":"true","timeout_s":-5}"#, 1),
        ("not json", 5),
    ] {
        assert_eq!(r.shell_timeout(raw), Duration::from_secs(want), "{raw}");
    }
}

fn offer(mode: &str) -> Offer {
    Offer {
        mode: mode.into(),
        ..Offer::default()
    }
}

fn everything(mode: &str) -> Offer {
    Offer {
        ask: true,
        agents: true,
        message: true,
        search: true,
        schedule: true,
        ..offer(mode)
    }
}

#[test]
fn a_turn_is_sent_what_it_offers() {
    let base = [
        "read",
        "read_image",
        "grep",
        "write",
        "edit",
        "todo_write",
        "bash",
        "processes",
    ];
    assert_eq!(names(&offer("execute")), base);
    let execute = || offer("execute");
    for (name, extra, only) in [
        (
            "ask_user_question",
            4,
            Offer {
                ask: true,
                ..execute()
            },
        ),
        (
            "subagent",
            1,
            Offer {
                agents: true,
                ..execute()
            },
        ),
        (
            "send_message",
            1,
            Offer {
                message: true,
                ..execute()
            },
        ),
        (
            "web_search",
            1,
            Offer {
                search: true,
                ..execute()
            },
        ),
        (
            "schedule",
            1,
            Offer {
                schedule: true,
                ..execute()
            },
        ),
    ] {
        let sent = names(&only);
        assert!(
            sent.contains(&name) && sent.len() == base.len() + extra,
            "{sent:?}"
        );
    }
    let all = everything("execute");
    assert_eq!(names(&all).len(), all_count());
    assert!(
        schemas(&all)
            .iter()
            .all(|t| !t.function.description.is_empty())
    );

    let plan = everything("plan");
    assert_eq!(names(&plan), names(&all));
    for name in ["write", "edit", "todo_write"] {
        assert!(!plan.in_mode(name) && all.in_mode(name), "{name}");
    }
    for name in ["write_plan", "exit_plan_mode"] {
        assert!(plan.in_mode(name) && !all.in_mode(name), "{name}");
    }

    let minimal = Offer {
        set: "minimal".into(),
        ..everything("execute")
    };
    assert_eq!(
        names(&minimal),
        ["read", "write", "edit", "bash", "processes"]
    );
    assert!(in_set(&"".into(), &[], "grep") && !in_set(&"odd".into(), &[], "read"));

    let picked = pick(&["bash".to_owned(), "read".to_owned()]).unwrap();
    assert_eq!(picked, ["read", "bash", "processes"]);
    let custom = Offer {
        set: "custom".into(),
        custom: picked.clone(),
        ..execute()
    };
    assert!(names(&custom) == picked && !custom.in_set("write"));
}

#[test]
fn the_settings_list_the_parameters() {
    let specs = debug_tools(&everything("execute"));
    assert_eq!(specs.len(), all_count());
    let of = |name: &str| {
        let spec = specs.iter().find(|s| s.name == name).unwrap();
        let params = spec.params.iter().flatten();
        params
            .map(|p| (p.name.as_str(), p.required, p.minimum))
            .collect::<Vec<_>>()
    };
    assert_eq!(of("write"), [("path", true, None), ("content", true, None)]);
    assert_eq!(of("edit")[0].0, "path");
    assert_eq!(
        of("read"),
        [
            ("limit", false, Some(1)),
            ("offset", false, Some(1)),
            ("path", true, None)
        ]
    );
    assert!(of("bash").contains(&("timeout_s", false, Some(1))));
    let required: Vec<&str> = of("subagent").iter().filter(|p| p.1).map(|p| p.0).collect();
    assert_eq!(required, ["agent", "task", "title"]);
    assert!(specs.iter().all(|s| s.tokens > 0));
}

#[test]
fn attached_media_is_told_by_name_and_content() {
    let dir = tempfile::tempdir().unwrap();
    let attach = |name: &str, data: &[u8]| {
        let path = dir.path().join(name);
        fs::write(&path, data).unwrap();
        read_attachment(path.to_str().unwrap())
    };
    let zip = [b"PK\x03\x04".as_slice(), &[0; 64]].concat();
    let office = "application/vnd.openxmlformats-officedocument";
    for (name, data, mime) in [
        (
            "paper.pdf",
            b"%PDF-1.7\n".as_slice(),
            "application/pdf".to_owned(),
        ),
        (
            "Notes.DOCX",
            &zip,
            format!("{office}.wordprocessingml.document"),
        ),
        (
            "deck.pptx",
            &zip,
            format!("{office}.presentationml.presentation"),
        ),
        ("sheet.xlsx", &zip, format!("{office}.spreadsheetml.sheet")),
        (
            "clip.mp4",
            b"\0\0\0\x20ftypisom\0\0\x02\0",
            "video/mp4".to_owned(),
        ),
        (
            "clip.mov",
            b"\0\0\0\x14ftypqt  ",
            "video/quicktime".to_owned(),
        ),
        ("old.mov", b"\0\0\0\x08wide", "video/quicktime".to_owned()),
        (
            "clip.mkv",
            b"\x1a\x45\xdf\xa3\x01",
            "video/x-matroska".to_owned(),
        ),
        (
            "clip.webm",
            b"\x1a\x45\xdf\xa3\x01",
            "video/webm".to_owned(),
        ),
    ] {
        let got = attach(name, data).unwrap();
        let video = mime.starts_with("video/");
        let kind = if video {
            AttachmentKind::Video
        } else {
            AttachmentKind::Document
        };
        assert_eq!(
            (got.kind, got.mime, got.bytes),
            (kind, mime.as_str(), data.len() as u64),
            "{name}"
        );
        assert_eq!(got.content, "");
    }
    assert_eq!(
        attach("fake.pdf", b"hello\n").unwrap().kind,
        AttachmentKind::Text
    );
    refused(attach("archive.zip", &zip), "neither text nor an image");
    refused(
        attach("big.txt", &vec![b'x'; (256 << 10) + 1]),
        "the file is 256 kb, the limit is 256 kb",
    );
    refused(
        read_attachment("notes.md"),
        "attach notes.md: the path is not absolute",
    );
    refused(
        read_attachment(dir.path().to_str().unwrap()),
        "that is a folder",
    );
    refused(attach("none", b""), "the file is empty");
}

/// A provider that records what it was asked and gives a set answer, or waits
/// to be cancelled.
struct Fake {
    answer: Option<Result<Results, Error>>,
    asked: Mutex<Vec<Query>>,
}

impl search::Provider for Fake {
    fn name(&self) -> &'static str {
        search::NAME_EXA
    }
    fn search<'a>(&'a self, cancel: &'a CancellationToken, q: &'a Query) -> Searching<'a, Results> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(q.clone());
            if let Some(answer) = &self.answer {
                return answer.clone();
            }
            cancel.cancelled().await;
            Err(Error {
                message: "search: context canceled".into(),
                canceled: true,
            })
        })
    }
    fn check<'a>(&'a self, _: &'a CancellationToken) -> Searching<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

fn searcher(answer: Option<Result<Results, Error>>) -> (Runner, Arc<Fake>) {
    let fake = Arc::new(Fake {
        answer,
        asked: Mutex::default(),
    });
    let r = Runner {
        output_limit: 16384,
        search_hits: 10,
        search_chars: 4000,
        search: Some(fake.clone()),
        ..Runner::default()
    };
    (r, fake)
}

fn two_hits() -> Results {
    let hit = |title: &str, url: &str, body: &str, published: &str| search::Hit {
        title: title.into(),
        url: url.into(),
        body: body.into(),
        published: published.into(),
    };
    Results {
        hits: vec![
            hit(
                "Working with Errors",
                "https://go.dev/blog/go1.13-errors",
                "excerpt one",
                "",
            ),
            hit(
                "Best Practices",
                "https://example.org/best",
                "excerpt two",
                "2024-05-24T00:00:00.000Z",
            ),
        ],
        mode: search::MODE_EXCERPTS.into(),
        chars: 4000,
        dropped: 0,
    }
}

#[tokio::test]
async fn a_search_is_written_out() {
    let (r, _) = searcher(Some(Ok(two_hits())));
    let raw = r#"{"query":"go errors","results":2,"since":"2024-01-01"}"#;
    let got = r.web_search(&never(), raw).await.unwrap();
    assert_eq!(
        got.output,
        "2 results for \"go errors\".\n\n1. Working with Errors\nhttps://go.dev/blog/go1.13-errors\n\nexcerpt one\n\n2. Best Practices\nhttps://example.org/best\npublished 2024-05-24T00:00:00.000Z\n\nexcerpt two\n"
    );
    assert_eq!(
        gojson::to_string(&got.meta).unwrap(),
        r#"{"chars":4000,"hits":[{"published":"","title":"Working with Errors","url":"https://go.dev/blog/go1.13-errors"},{"published":"2024-05-24T00:00:00.000Z","title":"Best Practices","url":"https://example.org/best"}],"mode":"excerpts","provider":"exa","query":"go errors","since":"2024-01-01"}"#
    );

    let dropping = |hits, dropped| {
        searcher(Some(Ok(Results {
            hits,
            dropped,
            ..two_hits()
        })))
        .0
    };
    for (r, want) in [
        (dropping(vec![], 0), "No results for \"q\"."),
        (
            dropping(vec![], 3),
            "No usable results for \"q\": 3 came back with no address.",
        ),
        (
            dropping(two_hits().hits, 1),
            "\n1 further result had no address and was dropped.\n",
        ),
        (
            dropping(two_hits().hits, 2),
            "\n2 further results had no address and were dropped.\n",
        ),
    ] {
        let got = r.web_search(&never(), r#"{"query":"q"}"#).await.unwrap();
        assert!(got.output.ends_with(want), "{}", got.output);
        assert_eq!(meta(&got, "since"), Value::Null);
    }
    let mut r = dropping(two_hits().hits, 0);
    r.output_limit = 100;
    let got = r.web_search(&never(), r#"{"query":"q"}"#).await.unwrap();
    assert!(got.truncated && got.output.contains("bytes omitted"));
}

#[tokio::test]
async fn a_search_asks_for_what_its_budget_holds() {
    for (raw, chars, want) in [
        (r#"{"query":"q","results":50}"#, 4000, 10),
        (r#"{"query":"q","results":25}"#, 500, 2),
        (r#"{"query":"q","results":3}"#, 4000, 3),
        (r#"{"query":"q"}"#, 4000, 10),
        (r#"{"query":"q"}"#, 100, 1),
        (r#"{"query":" q ","full":true}"#, 4000, 2),
    ] {
        let (mut r, fake) = searcher(Some(Ok(two_hits())));
        r.search_chars = chars;
        r.web_search(&never(), raw).await.unwrap();
        let asked = fake.asked.lock().unwrap();
        assert_eq!(
            (asked[0].text.as_str(), asked[0].hits, asked[0].chars),
            ("q", want, chars),
            "{raw}"
        );
        assert_eq!(asked[0].full, raw.contains("full"));
    }
}

#[tokio::test]
async fn a_search_is_refused_or_runs_out_of_time() {
    let (mut r, fake) = searcher(Some(Err(
        "search returned 401 Unauthorized: Invalid API key"
            .to_owned()
            .into(),
    )));
    let none = never();
    refused(
        r.web_search(&none, r#"{"results":1}"#).await,
        "query is required",
    );
    refused(
        r.web_search(&none, r#"{"query":"q","since":"last week"}"#)
            .await,
        "since is not a date",
    );
    assert!(fake.asked.lock().unwrap().is_empty());
    refused(
        r.web_search(&none, r#"{"query":"q"}"#).await,
        "Invalid API key",
    );
    r.search = None;
    refused(
        r.web_search(&none, r#"{"query":"q"}"#).await,
        "web search is not configured",
    );

    let (mut r, _) = searcher(None);
    r.search_timeout = Duration::from_millis(100);
    let e = r.web_search(&none, r#"{"query":"q"}"#).await.unwrap_err();
    assert_eq!(e, "search: context deadline exceeded");
    r.search_timeout = Duration::from_secs(60);
    let cancel = never();
    cancel.cancel();
    let e = r.web_search(&cancel, r#"{"query":"q"}"#).await.unwrap_err();
    assert_eq!(e, "search: context canceled");
}

struct FakeMcp;

impl McpCaller for FakeMcp {
    fn call<'a>(
        &'a self,
        _: &'a CancellationToken,
        project: &'a str,
        server: &'a str,
        tool: &'a str,
        args: &'a str,
        _: Duration,
    ) -> McpCalling<'a> {
        Box::pin(async move {
            Ok(mcp_types::Rendered {
                text: format!("{project} {server} {tool} {args}"),
                images: vec![mcp_types::Image {
                    mime: "image/png".into(),
                    data: vec![1, 2],
                }],
                is_error: true,
            })
        })
    }
}

#[tokio::test]
async fn an_mcp_tool_runs_by_its_wire_name() {
    let offered = Offered {
        wire: "mcp__s__t_x".into(),
        server: "s".into(),
        tool: "t.x".into(),
        description: String::new(),
        schema: serde_json::value::RawValue::from_string("{}".into())
            .unwrap()
            .into(),
        read_only: false,
    };
    let r = Runner {
        root: "/p".into(),
        output_limit: 100,
        mcp: Some(Arc::new(FakeMcp)),
        mcp_tools: [(offered.wire.clone(), offered)].into(),
        ..Runner::default()
    };
    let got = r
        .call_mcp(&never(), "mcp__s__t_x", r#"{"a":1}"#)
        .await
        .unwrap();
    assert_eq!(got.output, r#"/p s t.x {"a":1}"#);
    assert_eq!(
        gojson::to_string(&got.meta).unwrap(),
        r#"{"error":true,"server":"s","tool":"t.x"}"#
    );
    let image = &got.images[0];
    assert_eq!(
        (image.path.as_str(), image.bytes, image.abs.as_str()),
        ("s · t.x", 2, "")
    );
    refused(
        r.call_mcp(&never(), "mcp__s__gone", "{}").await,
        "no tool named mcp__s__gone: no MCP server offers it this turn",
    );
}
