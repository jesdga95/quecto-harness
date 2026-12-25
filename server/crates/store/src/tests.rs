use super::*;
use gostd::Time;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, SystemTime};

/// A folder of its own, removed with the value.
struct Temp(String);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(new_id());
        fs::create_dir_all(&dir).unwrap();
        Temp(dir.to_str().unwrap().to_owned())
    }
    fn join(&self, name: &str) -> String {
        gostd::path::join(&[&self.0, name])
    }
    fn open(&self) -> Sessions {
        Sessions::open(&self.0).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const HOUR: Duration = Duration::from_secs(3600);

fn entry(seq: i64, kind: &str, role: &str, content: &str, at: Time) -> Entry {
    Entry {
        seq,
        kind: kind.into(),
        role: role.into(),
        content: content.into(),
        visible: true,
        at,
        ..Entry::default()
    }
}

fn sample(id: &str, updated: Time) -> Session {
    let call = llm::ToolCall {
        id: "call_0".into(),
        kind: "function".into(),
        function: llm::FunctionCall {
            name: "bash".into(),
            arguments: r#"{"command":"ls"}"#.into(),
        },
    };
    let meta: BTreeMap<_, _> = [("before", 104857), ("after", 3120), ("n", 1)]
        .map(|(k, v)| (k.to_owned(), v.into()))
        .into();
    Session {
        id: id.into(),
        project: "/proj".into(),
        agent: "agt_alpha".into(),
        model: "Alpha-12B".into(),
        title: "list the files here".into(),
        context_base: Some(ContextBase {
            system: 154,
            rules: 287,
            tools: 1026,
        }),
        created: updated - Duration::from_secs(60),
        updated,
        n_ctx: 131072,
        n_ctx_source: "props".into(),
        compactions: 1,
        entries: vec![
            entry(1, "user", "user", "list the files here", updated),
            Entry {
                reasoning: "bash with ls".into(),
                usage: Some(CallUsage {
                    reported: true,
                    prompt: 4193,
                    completion: 118,
                    cached: Some(3968),
                    tool_tokens: 1026,
                    first_ms: 640,
                    gen_ms: 2210,
                    total_ms: 2900,
                    per_second: 53.4,
                    ..CallUsage::default()
                }),
                tool_calls: vec![call],
                ..entry(2, "assistant", "assistant", "", updated)
            },
            Entry {
                tool_call_id: "call_0".into(),
                tool_name: "bash".into(),
                exit_code: Some(0),
                todo_note: "In hand: Add the handler.".into(),
                permission: Some(PermissionRecord {
                    id: "perm_1".into(),
                    tool: "bash".into(),
                    command: "ls".into(),
                    decision: "always".into(),
                    prefix: "ls".into(),
                    ..PermissionRecord::default()
                }),
                ..entry(3, "tool", "tool", "AGENTS.md\n\nexit code: 0", updated)
            },
            Entry {
                in_context: true,
                meta,
                ..entry(
                    4,
                    "compaction",
                    "user",
                    "Summary of earlier work:\nx\n\nContinue.",
                    updated,
                )
            },
            entry(5, "error", "", "turn limit reached", updated),
            entry(6, "status", "", "Stopped", updated),
        ]
        .into(),
        ..Session::default()
    }
}

fn ids(list: &[Summary]) -> Vec<&str> {
    list.iter().map(|s| s.id.as_str()).collect()
}

#[test]
fn matches_the_format_table() {
    #[derive(serde::Deserialize)]
    struct Row {
        file: String,
        #[serde(default)]
        rejected: bool,
        #[serde(default)]
        saved_as: String,
        #[serde(default)]
        last_measured: i64,
    }
    #[derive(serde::Deserialize)]
    struct Table {
        documents: Vec<Row>,
        title: BTreeMap<String, String>,
    }
    let raw = include_str!("../../../../conformance/tables/session_formats.json");
    let table: Table = serde_json::from_str(raw).unwrap();
    assert!(table.documents.len() >= 11 && table.title.len() >= 4);
    for row in table.documents {
        let got = gostd::from_str::<Session>(&row.file);
        assert_eq!(got.is_err(), row.rejected, "{}", row.file);
        let Ok(session) = got else { continue };
        assert_eq!(gojson::to_string(&session).unwrap(), row.saved_as);
        let at = last_measured(&session.entries).map_or(-1, |(i, _)| i as i64);
        assert_eq!(at, row.last_measured, "{}", row.file);
    }
    for (text, want) in table.title {
        assert_eq!(title(&text), want);
    }
}

#[test]
fn every_entry_kind_round_trips() {
    let dir = Temp::new();
    let s = dir.open();
    let session = sample(&new_id(), Time::now_utc());
    s.save(&session).unwrap();
    let back = s.load(&session.id).unwrap();
    assert_eq!(back, session);
    let path = dir.join(&format!("{}.json", session.id));
    let raw = fs::read_to_string(&path).unwrap();
    assert_eq!(raw, gojson::to_string(&back).unwrap() + "\n");
    assert!(raw.contains(r#""in_context":false,"visible":true"#));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn the_index_is_built_at_open() {
    let dir = Temp::new();
    let s = dir.open();
    let now = Time::now_utc();
    s.save(&sample(&new_id(), now - HOUR)).unwrap();
    s.save(&sample(&new_id(), now)).unwrap();
    s.save(&Session {
        project: "/other".into(),
        ..sample(&new_id(), now)
    })
    .unwrap();
    let again = dir.open();
    assert_eq!(again.list("").len(), 3);
    let list = again.list("/proj");
    assert!(list.len() == 2 && list[0].updated > list[1].updated);
    assert!(list[0].messages == 6 && list[0].bytes > 0);
    assert_eq!(list, s.list("/proj"));
}

#[test]
fn fill_is_the_last_measured_call() {
    let dir = Temp::new();
    let s = dir.open();
    let mut session = sample(&new_id(), Time::now_utc());
    let at = |s: &Session| last_measured(&s.entries).map(|(i, _)| i);
    assert_eq!(at(&session), None);
    session.entries[3].in_context = false;
    assert_eq!(at(&session), Some(1));
    session.entries[3].in_context = true;
    let usage = |u| Entry {
        usage: Some(u),
        ..Entry::default()
    };
    session.entries.push(usage(CallUsage {
        reported: true,
        prompt: 3200,
        completion: 40,
        ..CallUsage::default()
    }));
    session.entries.push(usage(CallUsage {
        stopped: true,
        ..CallUsage::default()
    }));
    s.save(&session).unwrap();
    assert_eq!(at(&session), Some(6));
    assert_eq!(s.list("/proj")[0].fill, 3240);
}

#[test]
fn a_corrupt_file_is_skipped() {
    let dir = Temp::new();
    let good = sample(&new_id(), Time::now());
    dir.open().save(&good).unwrap();
    fs::write(dir.join("sess_aaaaaaaaaaaaaaaa.json"), "{not json").unwrap();
    fs::write(dir.join("notes.txt"), "ignored").unwrap();
    assert_eq!(ids(&dir.open().list("")), [&good.id]);
}

#[test]
fn unknown_ids_are_not_found() {
    let dir = Temp::new();
    let s = dir.open();
    assert_eq!(s.load("sess_aaaaaaaaaaaaaaaa"), Err(Error::NotFound));
    assert_eq!(s.load("../../etc/passwd"), Err(Error::NotFound));
    assert_eq!(s.delete("sess_aaaaaaaaaaaaaaaa"), Err(Error::NotFound));
    assert_eq!(s.delete("../x"), Err(Error::NotFound));
    assert!(s.save(&Session::default()).is_err());
}

#[test]
fn delete_removes_the_file_its_folder_and_the_index() {
    let dir = Temp::new();
    let s = dir.open();
    let session = sample(&new_id(), Time::now());
    s.save(&session).unwrap();
    fs::create_dir_all(s.spill_dir(&session.id)).unwrap();
    assert!(s.has(&session.id));
    s.delete(&session.id).unwrap();
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    assert!(s.list("").is_empty() && !s.has(&session.id));
}

#[test]
fn concurrent_saves() {
    let dir = Temp::new();
    let s = dir.open();
    let both = [
        sample(&new_id(), Time::now()),
        sample(&new_id(), Time::now()),
    ];
    std::thread::scope(|scope| {
        for i in 0..20 {
            let (s, session) = (&s, &both[i % 2]);
            scope.spawn(move || {
                s.save(session).unwrap();
                s.list("/proj");
            });
        }
    });
    assert_eq!(s.list("").len(), 2);
}

#[test]
fn ids_and_titles() {
    assert!(gostd::is_id("sess_", &new_id()));
    assert_eq!(title("first line\nsecond line"), "first line second line");
    assert_eq!(title(&"é".repeat(100)).chars().count(), 60);
}

#[test]
fn uploads_are_pruned_and_trimmed() {
    let dir = Temp::new();
    let uploads = Uploads::open(&dir.join("uploads")).unwrap();
    let old = uploads.save("Pasted text.txt", b"stale").unwrap();
    let fresh = uploads.save("Pasted image.png", b"recent").unwrap();
    let stale = SystemTime::now() - uploads::UPLOAD_LIFE - HOUR;
    fs::File::open(gostd::path::dir(&old))
        .unwrap()
        .set_modified(stale)
        .unwrap();
    uploads.prune();
    assert!(fs::metadata(&old).is_err() && fs::metadata(&fresh).is_ok());

    let long = uploads.save(&("n".repeat(300) + ".txt"), b"x").unwrap();
    let name = gostd::path::base(&long);
    assert!(
        name.len() == uploads::MAX_UPLOAD_NAME && name.ends_with(".txt"),
        "{name}"
    );
    let accents = uploads.save(&("é".repeat(300) + ".md"), b"x").unwrap();
    assert!(gostd::path::base(&accents).len() <= uploads::MAX_UPLOAD_NAME);
    for (name, want) in [("../../x", "x"), ("..", "Pasted file"), ("", "Pasted file")] {
        let path = uploads.save(name, b"x").unwrap();
        assert!(
            gostd::path::base(&path) == want && path.starts_with(&dir.0),
            "{path}"
        );
    }
}

#[test]
fn files_round_trip_and_guard_the_id() {
    let dir = Temp::new();
    let files = Files::open(&dir.join("files")).unwrap();
    let src = dir.join("shot.png");
    fs::write(&src, "not really a png").unwrap();
    let (id, size) = files.put(&src).unwrap();
    assert_eq!(
        (size, files.read(&id).unwrap()),
        (16, b"not really a png".to_vec())
    );
    for bad in [
        "",
        "..",
        "../config.json",
        "file_x",
        &format!("{id}/../../config.json"),
    ] {
        assert!(files.path(bad).is_err(), "{bad}");
    }
    files.remove(&id).unwrap();
    assert!(files.read(&id).is_err());
    files.remove(&id).unwrap();
    let (id, _) = files.put_bytes(b"abc").unwrap();
    assert_eq!(files.read(&id).unwrap(), b"abc");
    assert_eq!(files.discard(std::slice::from_ref(&id)), (vec![], vec![]));
    assert!(files.read(&id).is_err());
}

#[test]
fn a_file_that_cannot_be_deleted_is_set_aside() {
    let dir = Temp::new();
    let files = Files::open(&dir.0).unwrap();
    // A folder in the file's place fails the removal whatever the process may do.
    let id = new_file_id();
    fs::create_dir_all(dir.join(&id)).unwrap();
    let aside = dir.join(&format!("{id}.removing"));
    assert_eq!(files.discard(&[id]), (vec![aside], vec![]));
}

#[test]
fn a_session_carries_its_agent_and_base() {
    let dir = Temp::new();
    let id = "sess_aaaaaaaaaaaaaaaa";
    dir.open().save(&sample(id, Time::now())).unwrap();
    let again = dir.open();
    let got = again.load(id).unwrap();
    assert_eq!(
        (got.agent.as_str(), got.context_base.unwrap().rules),
        ("agt_alpha", 287)
    );
    assert_eq!(again.list("/proj")[0].agent, "agt_alpha");
}

#[test]
fn child_sessions_are_listed_only_under_their_launcher() {
    let dir = Temp::new();
    let s = dir.open();
    let now = Time::now();
    let parent = sample("sess_aaaaaaaaaaaaaaaa", now);
    let mut child = sample("sess_bbbbbbbbbbbbbbbb", now + Duration::from_secs(1));
    child.parent = parent.id.clone();
    child.entries.push(Entry {
        from: "Reviewer".into(),
        ..entry(7, "user", "user", "review it", now)
    });
    let other = sample("sess_cccccccccccccccc", now + Duration::from_secs(2));
    for doc in [&parent, &child, &other] {
        s.save(doc).unwrap();
    }
    let again = dir.open();
    for st in [&s, &again] {
        assert_eq!(ids(&st.list("/proj")), [&other.id, &parent.id]);
        let kids = st.children(&parent.id);
        assert!(ids(&kids) == [&child.id] && kids[0].parent == parent.id);
        assert!(st.children(&other.id).is_empty() && st.children("").is_empty());
    }
    let back = again.load(&child.id).unwrap();
    assert_eq!(
        (&back.parent, back.entries.last().unwrap().from.as_str()),
        (&parent.id, "Reviewer")
    );
}

#[test]
fn the_list_is_newest_first() {
    let dir = Temp::new();
    let s = dir.open();
    let now = Time::now_utc();
    let docs = [now - 2 * HOUR, now - HOUR, now, now + HOUR].map(|t| sample(&new_id(), t));
    for doc in &docs {
        s.save(doc).unwrap();
    }
    let child = Session {
        parent: docs[0].id.clone(),
        ..sample(&new_id(), now + 2 * HOUR)
    };
    s.save(&child).unwrap();
    let want: Vec<&str> = docs.iter().rev().map(|d| d.id.as_str()).collect();
    assert_eq!(ids(&s.list("/proj")), want);
    assert_eq!(ids(&dir.open().list("/proj")), want);
}

#[test]
fn opening_files_deletes_what_was_set_aside() {
    let dir = Temp::new();
    let [aside, kept, other] = [
        "file_aaaaaaaaaaaaaaaa.removing",
        "file_bbbbbbbbbbbbbbbb",
        "notes.removing",
    ]
    .map(|n| dir.join(n));
    for p in [&aside, &kept, &other] {
        fs::write(p, "x").unwrap();
    }
    Files::open(&dir.0).unwrap();
    assert!(
        fs::metadata(&aside).is_err()
            && fs::metadata(&kept).is_ok()
            && fs::metadata(&other).is_ok()
    );
}

#[test]
fn an_old_session_with_broken_text_loads_as_go_reads_it() {
    let dir = Temp::new();
    let id = new_id();
    let mut raw = format!(
        r#"{{"id":"{id}","title":"half \ud83d","entries":[{{"seq":1,"kind":"user","content":"a"#
    )
    .into_bytes();
    raw.extend_from_slice(b"\xe2\x82");
    raw.extend_from_slice(br#"b\udc00"}]}"#);
    fs::write(dir.join(&format!("{id}.json")), raw).unwrap();

    let store = dir.open();
    assert!(store.has(&id), "the file was skipped");
    let session = store.load(&id).unwrap();
    assert_eq!(session.title, "half \u{FFFD}");
    assert_eq!(session.entries[0].content, "a\u{FFFD}\u{FFFD}b\u{FFFD}");
    store.save(&session).unwrap();
    assert_eq!(store.load(&id).unwrap().entries, session.entries);
}

#[test]
fn numbers_are_saved_as_they_were_read() {
    let dir = Temp::new();
    let store = dir.open();
    let mut sess = sample(&new_id(), Time::now());
    for i in 1..500 {
        let rate = f64::from(i) * 1.37 / 0.7;
        let mut e = entry(i.into(), "assistant", "assistant", "ok", Time::now());
        e.meta.insert("tok_per_s".into(), rate.into());
        sess.entries.push(e);
    }
    store.save(&sess).unwrap();
    let path = dir.join(&format!("{}.json", sess.id));
    let written = fs::read(&path).unwrap();
    store.save(&store.load(&sess.id).unwrap()).unwrap();
    assert!(fs::read(&path).unwrap() == written, "a number changed");
}
