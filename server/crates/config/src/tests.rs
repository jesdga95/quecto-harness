use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// A folder of its own, removed with the value.
struct Temp(String);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("qh-config-{}", gostd::base32_id::<10>(16)));
        fs::create_dir_all(&dir).unwrap();
        Temp(dir.to_str().unwrap().to_owned())
    }
    fn join(&self, name: &str) -> String {
        gostd::path::join(&[&self.0, name])
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open() -> (Temp, Store) {
    let dir = Temp::new();
    let paths = Paths::at(&dir.0);
    paths.ensure_dirs().unwrap();
    let store = Store::open(paths).unwrap();
    (dir, store)
}

fn some(v: &str) -> Option<String> {
    Some(v.to_owned())
}
fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}
fn resolve(f: File) -> (Config, Vec<String>) {
    f.resolve(&Config::default())
}
/// A file holding one named agent, so a case names only the field it is about.
fn one(mut a: FileAgent) -> File {
    a.id = a.id.or(some("agt_aaaaaaaaaaaaaaaa"));
    a.name = a.name.or(some("Local"));
    File {
        agents: vec![a],
        ..File::default()
    }
}
fn named(name: &str) -> Agent {
    Agent {
        name: name.to_owned(),
        ..Agent::default()
    }
}
fn json<T: serde::Serialize>(v: &T) -> String {
    gojson::to_string(v).unwrap()
}
fn mode_of(path: &str) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Agents without an id are given a random one, which the table writes as <new>.
fn hide_new_ids(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("agt_") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.get(..20).is_some_and(|id| gostd::is_id("agt_", id)) {
            out.push_str("<new>");
            rest = &rest[20..];
        } else {
            out.push_str("agt_");
            rest = &rest[4..];
        }
    }
    out + rest
}

#[test]
fn matches_the_resolve_table() {
    #[derive(serde::Deserialize)]
    struct Row<'a> {
        file: String,
        #[serde(borrow)]
        resolved: &'a serde_json::value::RawValue,
        notes: Option<Vec<String>>,
    }
    let raw = include_str!("../../../../conformance/tables/config_resolve.json");
    let rows: Vec<Row> = serde_json::from_str(raw).unwrap();
    assert!(rows.len() >= 46);
    for row in rows {
        let file: File = gostd::from_str(&row.file).unwrap();
        let defaults = Config {
            shell: "/bin/sh".into(),
            ..Config::default()
        };
        let (c, notes) = file.resolve(&defaults);
        // The table writes < and > as they are.
        let want = json(&row.resolved).replace("\\u003cnew\\u003e", "<new>");
        assert_eq!(hide_new_ids(&json(&c.file())), want, "{}", row.file);
        let notes: Vec<String> = notes.iter().map(|n| hide_new_ids(n)).collect();
        assert_eq!(notes, row.notes.unwrap_or_default(), "{}", row.file);
    }
}

#[test]
fn defaults_when_the_file_is_absent() {
    let (_dir, s) = open();
    let c = s.config();
    assert_eq!(
        (c.listen.as_str(), c.mode, c.compact_at),
        ("127.0.0.1:7331", Mode::Ask, 0.8)
    );
    for f in [&s.paths().config, &s.paths().allowlist] {
        assert_eq!(mode_of(f), 0o600, "{f}");
    }
}

#[test]
fn resolve_clamps() {
    let agent = |a: FileAgent| one(a);
    let none = FileAgent::default;
    let d = Config::default();
    type Check = Box<dyn Fn(&Config) -> bool>;
    let listen = d.listen.clone();
    let listen2 = listen.clone();
    let cases: Vec<(File, Check, &str)> = vec![
        (
            File {
                listen: some("nonsense"),
                ..File::default()
            },
            Box::new(move |c| c.listen == listen),
            "listen",
        ),
        (
            File {
                listen: some("127.0.0.1:0"),
                ..File::default()
            },
            Box::new(move |c| c.listen == listen2),
            "listen",
        ),
        (
            agent(FileAgent {
                url: some("ftp://x"),
                ..none()
            }),
            Box::new(|c| c.agents[0].url.is_empty()),
            "address",
        ),
        (
            agent(FileAgent {
                effort: some("extreme"),
                ..none()
            }),
            Box::new(|c| c.agents[0].effort == Effort::Medium),
            "effort",
        ),
        (
            agent(FileAgent {
                protocol: some("grpc"),
                ..none()
            }),
            Box::new(|c| c.agents[0].protocol == "llamacpp"),
            "protocol",
        ),
        (
            File {
                compact_at: Some(1.5),
                ..File::default()
            },
            Box::new(|c| c.compact_at == 0.8),
            "compact_at",
        ),
        (
            File {
                shell: some("sh"),
                ..File::default()
            },
            Box::new(|c| c.shell == "/bin/sh"),
            "shell",
        ),
        (
            File {
                command_timeout_s: Some(99999),
                ..File::default()
            },
            Box::new(|c| c.command_timeout.as_secs() == 120),
            "command_timeout_s",
        ),
        (
            File {
                output_limit_bytes: Some(10),
                ..File::default()
            },
            Box::new(|c| c.output_limit_bytes == 16384),
            "output_limit_bytes",
        ),
        (
            agent(FileAgent {
                temperature: Some(2.5),
                ..none()
            }),
            Box::new(|c| c.agents[0].temperature.is_none()),
            "temperature",
        ),
        (
            agent(FileAgent {
                top_p: Some(-0.1),
                ..none()
            }),
            Box::new(|c| c.agents[0].top_p.is_none()),
            "top_p",
        ),
        (
            agent(FileAgent {
                concurrency: Some(0),
                ..none()
            }),
            Box::new(|c| c.agents[0].concurrency == DEFAULT_CONCURRENCY),
            "concurrency",
        ),
        (
            agent(FileAgent {
                max_context: Some(64),
                ..none()
            }),
            Box::new(|c| c.agents[0].max_context.is_none()),
            "max_context",
        ),
        (
            File {
                toolset: some("everything"),
                ..File::default()
            },
            Box::new(|c| c.toolset == Toolset::Full),
            "toolset",
        ),
        (
            File {
                agent: some("agt_gone"),
                ..File::default()
            },
            Box::new(|c| c.agent_id.is_empty()),
            "agt_gone",
        ),
        (
            File {
                projects: strings(&["relative/path"]),
                ..File::default()
            },
            Box::new(|c| c.projects.is_empty()),
            "project",
        ),
    ];
    for (file, want, says) in cases {
        let (c, notes) = resolve(file);
        assert!(want(&c), "{says}: {c:?}");
        assert!(
            notes.len() == 1 && notes[0].contains(says),
            "{says}: {notes:?}"
        );
    }
}

#[test]
fn toolset_round_trip() {
    for want in ["full", "minimal"] {
        let (c, notes) = resolve(File {
            toolset: some(want),
            ..File::default()
        });
        assert!(notes.is_empty());
        let written: File = gostd::from_str(&json(&c.file())).unwrap();
        assert_eq!(written.toolset.as_deref(), Some(want));
        assert_eq!(resolve(written).0.toolset.as_str(), want);
    }
    assert_eq!(resolve(File::default()), (Config::default(), vec![]));
}

/// What is not set is written as no field, and reads back unset.
#[test]
fn sampling_round_trip() {
    let (mut c, notes) = resolve(one(FileAgent {
        temperature: Some(0.35),
        top_p: Some(0.0),
        ..FileAgent::default()
    }));
    assert!(notes.is_empty());
    assert_eq!(
        (c.agents[0].temperature, c.agents[0].top_p),
        (Some(0.35), Some(0.0))
    );
    let text = json(&c.file());
    assert!(text.contains(r#""temperature":0.35,"top_p":0,"#), "{text}");
    (c.agents[0].temperature, c.agents[0].top_p) = (None, None);
    let text = json(&c.file());
    assert!(
        !text.contains("temperature") && !text.contains("top_p"),
        "{text}"
    );
    let (back, notes) = resolve(gostd::from_str(&text).unwrap());
    assert!(notes.is_empty() && back.agents[0].temperature.is_none());
}

#[test]
fn agent_window() {
    let mut a = Agent::default();
    assert_eq!(a.window(131072, "props"), (131072, "props"));
    assert_eq!(a.window(0, ""), (0, ""));
    a.max_context = Some(200_000);
    assert_eq!(a.window(131072, "props"), (200_000, "agent"));
}

#[test]
fn accepts_every_effort() {
    for e in ["auto", "off", "low", "medium", "high"] {
        let (c, notes) = resolve(one(FileAgent {
            effort: some(e),
            ..FileAgent::default()
        }));
        assert!(notes.is_empty() && c.agents[0].effort.as_str() == e, "{e}");
    }
}

#[test]
fn drops_duplicate_projects() {
    let (c, notes) = resolve(File {
        projects: strings(&["/a", "/a/", "/b"]),
        ..File::default()
    });
    assert!(notes.is_empty());
    assert_eq!(c.projects, ["/a", "/b"]);
}

#[test]
fn unknown_keys_are_ignored() {
    let (dir, s) = open();
    fs::write(&s.paths().config, r#"{"shell":"/bin/zsh","future_key":42}"#).unwrap();
    assert_eq!(
        Store::open(Paths::at(&dir.0)).unwrap().config().shell,
        "/bin/zsh"
    );
}

#[test]
fn bad_json_stops_startup() {
    let (dir, s) = open();
    fs::write(&s.paths().config, r#"{"effort":"#).unwrap();
    let e = Store::open(Paths::at(&dir.0)).unwrap_err().to_string();
    assert!(e.contains("delete the file"), "{e}");
}

#[test]
fn an_empty_project_list_is_still_written() {
    let text = json(&Config::default().file());
    assert!(text.contains(r#""projects":[]"#), "{text}");
}

#[test]
fn config_file_round_trip() {
    let agent = Agent {
        id: "agt_aaaaaaaaaaaaaaaa".into(),
        url: "http://127.0.0.1:8080".into(),
        key: "sk-secret".into(),
        protocol: "responses".into(),
        model: "Alpha-12B".into(),
        effort: Effort::Auto,
        preserve_reasoning: false,
        concurrency: 4,
        instructions: "Review Go, do not write it.".into(),
        ..named("Local")
    };
    let c = Config {
        mode: Mode::Full,
        projects: strings(&["/tmp/x"]),
        agent_id: agent.id.clone(),
        agents: vec![agent],
        ..Config::default()
    };
    let text = json(&c.file());
    let (back, notes) = resolve(gostd::from_str(&text).unwrap());
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(back, c);
    assert_eq!(back.agent(), Some(&c.agents[0]));
    for key in "listen agents agent permissions compact_at shell command_timeout_s output_limit_bytes projects id name enabled url key protocol model effort preserve_reasoning concurrency description instructions".split(' ') {
        assert!(text.contains(&format!("\"{key}\"")), "{key}");
    }
}

#[test]
fn a_description_is_one_bounded_line() {
    let long = "x".repeat(MAX_DESCRIPTION + 50);
    let accents = "é".repeat(MAX_DESCRIPTION);
    for (text, want) in [
        ("  Used for design work.  ", "Used for design work."),
        (
            "Used for design work.\nAnd nothing else.",
            "Used for design work.",
        ),
        (&long, &long[..MAX_DESCRIPTION]),
        (
            &format!("a{accents}"),
            &format!("a{}", &accents[..MAX_DESCRIPTION - 2]),
        ),
    ] {
        let (c, _) = resolve(one(FileAgent {
            description: some(text),
            ..FileAgent::default()
        }));
        assert_eq!(c.agents[0].description, want);
    }
}

#[test]
fn an_agent_without_concurrency_works_alone() {
    let (c, notes) = resolve(one(FileAgent::default()));
    assert!(notes.is_empty() && c.agents[0].concurrency == 1);
}

#[test]
fn calls_are_written_and_read_back() {
    let (mut c, notes) = resolve(one(FileAgent::default()));
    assert!(notes.is_empty() && c.agents[0].calls.is_empty());
    c.agents[0].calls = strings(&["agt_aaaaaaaaaaaaaaaa"]);
    let text = json(&c.file());
    assert!(
        text.contains(r#""calls":["agt_aaaaaaaaaaaaaaaa"]"#),
        "{text}"
    );
    let (back, notes) = resolve(gostd::from_str(&text).unwrap());
    assert!(notes.is_empty() && back.agents[0].calls == c.agents[0].calls);
}

#[test]
fn an_agent_id_is_minted() {
    let (c, notes) = resolve(File {
        agents: vec![FileAgent {
            name: some("Local"),
            ..FileAgent::default()
        }],
        ..File::default()
    });
    assert!(gostd::is_id("agt_", &c.agents[0].id));
    assert!(notes.len() == 1 && notes[0].contains(&c.agents[0].id));
    assert_ne!(new_agent_id(), new_agent_id());
}

fn file_agents(list: &[(&str, &str, &[&str])]) -> File {
    let agent = |(id, name, calls): &(&str, &str, &[&str])| FileAgent {
        id: some(id),
        name: some(name),
        calls: strings(calls),
        ..FileAgent::default()
    };
    File {
        agents: list.iter().map(agent).collect(),
        ..File::default()
    }
}

#[test]
fn drops_duplicate_agent_ids() {
    let (c, notes) = resolve(file_agents(&[
        ("agt_one", "First", &[]),
        ("agt_one", "Second", &[]),
    ]));
    assert!(c.agents.len() == 1 && c.agents[0].name == "First");
    assert!(notes.len() == 1 && notes[0].contains("Second"));
}

#[test]
fn drops_calls_to_unknown_agents() {
    let (c, notes) = resolve(file_agents(&[
        ("agt_one", "First", &["agt_two", "agt_gone"]),
        ("agt_two", "Second", &[]),
    ]));
    assert_eq!(c.agents[0].calls, ["agt_two"]);
    assert!(notes.len() == 1 && notes[0].contains("agt_gone"));
}

#[test]
fn removing_an_agent_takes_it_off_call_lists() {
    let (_dir, s) = open();
    let (_, worker) = s.add_agent(named("Worker")).unwrap();
    let (_, lead) = s
        .add_agent(Agent {
            calls: vec![worker.id.clone()],
            ..named("Lead")
        })
        .unwrap();
    assert_eq!(lead.calls.len(), 1);
    let cfg = s.remove_agent(&worker.id).unwrap();
    assert!(cfg.agent_by_id(&lead.id).unwrap().calls.is_empty());
}

#[test]
fn an_agent_being_filled_in_is_not_an_error() {
    let mut f = file_agents(&[("agt_one", "Local", &[])]);
    f.agents[0].url = some("");
    f.agent = some("agt_one");
    let (c, notes) = resolve(f);
    assert!(notes.is_empty() && c.agent().unwrap().url.is_empty());
}

#[test]
fn a_config_taken_before_a_write_stays_as_it_was() {
    let (_dir, s) = open();
    s.add_agent(Agent {
        temperature: Some(0.5),
        ..named("Local")
    })
    .unwrap();
    let before = s.config();
    s.update_agent(&before.agents[0].id, |a| {
        a.name = "Renamed".into();
        a.temperature = Some(1.5);
    })
    .unwrap();
    assert_eq!(
        (before.agents[0].name.as_str(), before.agents[0].temperature),
        ("Local", Some(0.5))
    );
    assert_eq!(s.config().agents[0].name, "Renamed");
}

#[test]
fn agent_lifecycle() {
    let (_dir, s) = open();
    let (cfg, first) = s
        .add_agent(Agent {
            url: "http://127.0.0.1:8080".into(),
            ..named("Local")
        })
        .unwrap();
    assert_eq!(cfg.agent_id, first.id);
    assert!(
        s.add_agent(named("local")).is_err(),
        "a name that differs only in case"
    );
    assert!(s.add_agent(named("  ")).is_err());
    let (_, second) = s.add_agent(named("Studio")).unwrap();
    assert_eq!(s.config().agent_id, first.id);
    assert_eq!(s.select_agent("agt_nothing"), Err(Error::NoSuchAgent));
    assert_eq!(s.select_agent(&second.id).unwrap().agent_id, second.id);
    assert_eq!(s.select_agent(&first.id).unwrap().agent_id, first.id);
    assert_eq!(s.agent_keys().len(), 2);
    assert_eq!(s.remove_agent(&first.id).unwrap().agent_id, second.id);
    let cfg = s.remove_agent(&second.id).unwrap();
    assert!(cfg.agents.is_empty() && cfg.agent_id.is_empty());
}

#[test]
fn disabling_the_active_agent_moves_the_selection() {
    let (_dir, s) = open();
    let (_, first) = s
        .add_agent(Agent {
            url: "http://127.0.0.1:8080".into(),
            model: "Alpha-12B".into(),
            ..named("Local")
        })
        .unwrap();
    let (_, second) = s.add_agent(named("Studio")).unwrap();
    let (cfg, stored) = s.update_agent(&first.id, |a| a.enabled = false).unwrap();
    assert_eq!(cfg.agent_id, second.id);
    assert_eq!((stored.url, stored.model), (first.url, first.model));
    let e = s.select_agent(&first.id).unwrap_err().to_string();
    assert_eq!(e, "Agent \"Local\" is disabled: enable it to select it");
    let (cfg, _) = s.update_agent(&second.id, |a| a.enabled = false).unwrap();
    assert!(cfg.agent_id.is_empty() && cfg.agents.len() == 2);
    let (cfg, _) = s.update_agent(&second.id, |a| a.enabled = true).unwrap();
    assert_eq!(cfg.agent_id, second.id);
}

#[test]
fn an_agent_key_is_stored_and_instructions_trimmed() {
    let (_dir, s) = open();
    s.add_agent(Agent {
        key: "sk-secret".into(),
        instructions: "  Be brief.\n".into(),
        ..named("Local")
    })
    .unwrap();
    let a = &s.config().agents[0];
    assert_eq!(
        (a.key.as_str(), a.instructions.as_str()),
        ("sk-secret", "Be brief.")
    );
}

#[test]
fn allow_match_table() {
    let (_dir, s) = open();
    for p in ["git status", "go test", "ls", "rm"] {
        s.add_allow("/proj", p).unwrap();
    }
    for (cmd, want) in [
        ("git status", Some("git status")),
        ("git status --short", Some("git status")),
        ("git statusfoo", None),
        ("go test ./...", Some("go test")),
        ("ls", Some("ls")),
        ("ls  -la", Some("ls")),
        ("rm -rf /", Some("rm")),
        ("rmdir x", None),
        ("", None),
        ("git", None),
    ] {
        assert_eq!(s.allow_match("/proj", cmd).as_deref(), want, "{cmd}");
    }
    assert_eq!(s.allow_match("/other", "ls"), None);
}

#[test]
fn the_allowlist_is_longest_first_and_persisted() {
    let (dir, s) = open();
    for p in ["go", "go test", "  ", "go test ./..."] {
        let _ = s.add_allow("/proj", p);
    }
    assert_eq!(s.allowlist("/proj"), ["go test ./...", "go test", "go"]);
    let again = Store::open(Paths::at(&dir.0)).unwrap();
    assert_eq!(
        again
            .allow_match("/proj", "go test ./... -run X")
            .as_deref(),
        Some("go test ./...")
    );
    s.remove_allow("/proj", "go test").unwrap();
    assert_eq!(s.allowlist("/proj").len(), 2);
    let raw = fs::read_to_string(&s.paths().allowlist).unwrap();
    assert_eq!(
        raw,
        "{\n  \"/proj\": [\n    \"go test ./...\",\n    \"go\"\n  ]\n}\n"
    );
}

#[test]
fn an_atomic_write_leaves_no_temp_file() {
    let dir = Temp::new();
    let path = dir.join("x.json");
    write_atomic(&path, b"first", 0o600).unwrap();
    write_atomic_no_sync(&path, b"second", 0o600).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_failed_atomic_write_leaves_nothing() {
    let dir = Temp::new();
    let path = dir.join("sub/x.json");
    let e = write_atomic(&path, b"data", 0o600).unwrap_err().to_string();
    assert!(
        e.starts_with(&format!(
            "Write {path}: open {}",
            dir.join("sub/.tmp-x.json-")
        )),
        "{e}"
    );
    assert!(
        e.ends_with(": no such file or directory: check the permissions on the state directory"),
        "{e}"
    );
    // A folder in the file's place fails the rename, after the data is written.
    fs::create_dir_all(dir.join("y/z")).unwrap();
    assert!(write_atomic(&dir.join("y"), b"data", 0o600).is_err());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn bad_permissions_fall_back_to_ask() {
    let (c, notes) = resolve(File {
        permissions: some("yolo"),
        ..File::default()
    });
    assert_eq!((c.mode, notes.len()), (Mode::Ask, 1));
}

#[test]
fn concurrent_updates() {
    let (_dir, s) = open();
    std::thread::scope(|scope| {
        for i in 0..20 {
            let s = &s;
            scope.spawn(move || {
                s.update(|c| c.mode = if i % 2 == 0 { Mode::Full } else { Mode::Ask })
                    .unwrap();
                s.add_allow("/proj", "cmd").unwrap();
                s.config();
                s.allow_match("/proj", "cmd x");
            });
        }
    });
    assert_eq!(s.allowlist("/proj").len(), 1);
}

#[test]
fn projects_are_added_first_and_resolved() {
    let (_dir, s) = open();
    let (one, two) = (Temp::new(), Temp::new());
    let real = |t: &Temp| gostd::path::eval_symlinks(&t.0).unwrap();
    assert_eq!(s.add_project(&one.0).unwrap().projects, [real(&one)]);
    assert_eq!(
        s.add_project(&two.0).unwrap().projects,
        [real(&two), real(&one)]
    );
    assert!(s.has_project(&real(&one)));
    assert!(s.add_project(&one.0).is_err(), "the same project twice");
    assert!(s.add_project(&one.join("missing")).is_err());
    fs::write(one.join("f"), "").unwrap();
    assert!(
        s.add_project(&one.join("f"))
            .unwrap_err()
            .to_string()
            .contains("is a file")
    );
    assert!(s.reorder_projects(&[real(&one)]).is_err());
    let order = [real(&one), real(&two)];
    assert_eq!(s.reorder_projects(&order).unwrap().projects, order);
    s.remove_project(&one.0).unwrap();
    assert!(s.remove_project(&two.0).unwrap().projects.is_empty());
}

#[test]
fn search_defaults() {
    let s = Config::default().search;
    assert_eq!(
        (s.provider.as_str(), s.max_hits, s.max_chars, s.timeout),
        ("", 10, 4000, DEFAULT_SEARCH_TIMEOUT)
    );
    assert_eq!(s.accounts.len(), 1);
    let a = &s.accounts[0];
    assert_eq!(
        (a.name.as_str(), a.url.as_str(), a.key.as_str()),
        ("exa", "https://api.exa.ai", "")
    );
    assert!(!s.enabled());
}

fn with_search(f: FileSearch) -> File {
    File {
        search: Some(f),
        ..File::default()
    }
}
fn exa(url: Option<&str>, key: Option<&str>) -> Vec<FileSearchAccount> {
    vec![FileSearchAccount {
        name: some("exa"),
        url: url.map(str::to_owned),
        key: key.map(str::to_owned),
    }]
}

#[test]
fn search_clamps() {
    let f = FileSearch::default;
    let d = Config::default().search;
    for (file, says) in [
        (
            FileSearch {
                provider: some("nope"),
                ..f()
            },
            "provider",
        ),
        (
            FileSearch {
                max_hits: Some(26),
                ..f()
            },
            "max_hits",
        ),
        (
            FileSearch {
                max_hits: Some(0),
                ..f()
            },
            "max_hits",
        ),
        (
            FileSearch {
                max_chars: Some(100),
                ..f()
            },
            "max_chars",
        ),
        (
            FileSearch {
                timeout_s: Some(121),
                ..f()
            },
            "timeout_s",
        ),
        (
            FileSearch {
                providers: exa(Some("ftp://x"), None),
                ..f()
            },
            "address",
        ),
    ] {
        let (c, notes) = resolve(with_search(file));
        assert_eq!(c.search, d, "{says}");
        assert!(notes.len() == 1 && notes[0].contains(says), "{notes:?}");
    }
}

#[test]
fn search_backfills_every_provider() {
    let mut providers = exa(Some("https://example.org"), None);
    providers[0].name = some("nope");
    let (c, notes) = resolve(with_search(FileSearch {
        providers,
        ..FileSearch::default()
    }));
    assert!(notes.len() == 1 && notes[0].contains("dropped"));
    assert_eq!(c.search.accounts, Config::default().search.accounts);
}

#[test]
fn search_round_trip_keeps_the_key() {
    let (c, notes) = resolve(with_search(FileSearch {
        provider: some("exa"),
        max_hits: Some(5),
        max_chars: Some(8000),
        timeout_s: Some(30),
        providers: exa(Some("https://api.exa.ai"), Some("sk-exa")),
        ..FileSearch::default()
    }));
    assert!(notes.is_empty() && c.search.enabled());
    assert_eq!(c.search.account().unwrap().key, "sk-exa");
    let text = json(&c.file());
    assert!(text.contains(r#""search":{"provider":"exa","paused":false,"max_hits":5,"max_chars":8000,"timeout_s":30,"providers":[{"name":"exa","url":"https://api.exa.ai","key":"sk-exa"}]}"#), "{text}");
    let (back, notes) = resolve(gostd::from_str(&text).unwrap());
    assert!(notes.is_empty());
    assert_eq!(back.search, c.search);
}

#[test]
fn search_needs_a_key() {
    let file = |key| FileSearch {
        provider: some("exa"),
        providers: exa(None, key),
        ..FileSearch::default()
    };
    assert!(!resolve(with_search(file(None))).0.search.enabled());
    assert!(resolve(with_search(file(Some("k")))).0.search.enabled());
}

#[test]
fn pausing_search_keeps_the_provider() {
    let (c, _) = resolve(with_search(FileSearch {
        provider: some("exa"),
        paused: Some(true),
        providers: exa(None, Some("k")),
        ..FileSearch::default()
    }));
    assert!(!c.search.enabled() && c.search.provider.as_str() == "exa");
    let mut back = resolve(c.file()).0;
    assert!(back.search.paused && !back.search.enabled());
    back.search.paused = false;
    assert!(back.search.enabled());
}

#[test]
fn a_failed_save_leaves_the_configuration_as_it_was() {
    let (_dir, s) = open();
    let (_, helper) = s.add_agent(named("Helper")).unwrap();
    s.add_agent(Agent {
        calls: vec![helper.id.clone()],
        ..named("Local")
    })
    .unwrap();
    let before = s.config();
    // A folder in the file's place fails the write whatever the process may do.
    let config = s.paths().config.clone();
    let saved = format!("{config}.saved");
    fs::rename(&config, &saved).unwrap();
    fs::create_dir_all(format!("{config}/x")).unwrap();
    let change = |c: &mut Config| {
        c.listen = "127.0.0.1:9999".into();
        c.agents[1].calls.clear();
    };
    assert!(s.update(change).is_err());
    assert_eq!(s.config(), before);
    fs::remove_dir_all(&config).unwrap();
    fs::rename(&saved, &config).unwrap();
    let after = s.update(change).unwrap();
    assert_eq!(
        (after.listen.as_str(), after.agents[1].calls.len()),
        ("127.0.0.1:9999", 0)
    );
    assert_eq!(s.config(), after);
}

#[test]
fn subagent_wait_defaults_to_the_background() {
    assert!(!Config::default().subagent_wait);
    let (c, _) = resolve(File {
        subagent_wait: Some(true),
        ..File::default()
    });
    assert!(c.subagent_wait && c.file().subagent_wait == Some(true));
}

#[test]
fn mcp_resolves() {
    let raw = r#"{"mcpServers": {
        "zeta":  {"command": "z", "args": ["--root", "{project}"], "env": {"K": "v"}},
        "figma": {"type": "http", "url": "http://127.0.0.1:3845/mcp", "read_only": true, "allow": ["b", "a", "a", " "]},
        "cline": {"type": "streamableHttp", "url": "https://x/mcp"},
        "bare":  {"url": "https://y/mcp", "timeout_s": 30, "enabled": false},
        "old":   {"type": "sse", "url": "https://z/sse"},
        "empty": {},
        "bad name!": {"command": "x"},
        "slow":  {"command": "s", "timeout_s": 0}
    }}"#;
    let file: FileMcp = gostd::from_str(raw).unwrap();
    let (servers, notes) = resolve_mcp(&file);
    let names: Vec<&str> = servers.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "bad name!",
            "bare",
            "cline",
            "empty",
            "figma",
            "old",
            "slow",
            "zeta"
        ]
    );
    let by = |n: &str| servers.iter().find(|s| s.name == n).unwrap();
    let figma = by("figma");
    assert!(
        figma.transport == Transport::Http
            && figma.read_only
            && figma.allow == ["a", "b"]
            && figma.usable()
    );
    assert!(by("cline").transport == Transport::Http && by("bare").transport == Transport::Http);
    let bare = by("bare");
    assert!(!bare.usable() && bare.problem.is_empty() && bare.timeout == Duration::from_secs(30));
    let zeta = by("zeta");
    assert!(zeta.transport == Transport::Stdio && zeta.per_project() && zeta.usable());
    for n in ["old", "empty", "bad name!", "slow"] {
        assert!(!by(n).problem.is_empty() && !by(n).usable(), "{n}");
    }
    assert_eq!(notes.len(), 4);
    assert_eq!(
        notes[2],
        "MCP server \"old\" cannot run. Type \"sse\" is not stdio or http."
    );
}

#[test]
fn mcp_is_stored() {
    let (dir, s) = open();
    let server = |name: &str| McpServer {
        name: name.into(),
        command: "x".into(),
        ..McpServer::default()
    };
    assert!(s.mcp().is_empty() && fs::metadata(&s.paths().mcp).is_err());
    assert!(s.set_mcp(&[server("a"), server("a")]).is_err());
    let gh = McpServer {
        enabled: true,
        transport: Transport::Stdio,
        env: [("T".to_owned(), "1".to_owned())].into(),
        ..server("gh")
    };
    let got = s.set_mcp(&[gh]).unwrap();
    assert!(got.len() == 1 && got[0].usable());
    s.allow_mcp("gh", "get.issue").unwrap();
    assert!(s.mcp_allows("mcp__gh__get_issue") && !s.mcp_allows("mcp__gh__get"));
    assert!(s.allow_mcp("nope", "x").is_err());
    assert_eq!(mode_of(&s.paths().mcp), 0o600);
    let srv = Store::open(Paths::at(&dir.0))
        .unwrap()
        .mcp_server("gh")
        .unwrap();
    assert!(srv.allows("get.issue") && srv.env["T"] == "1" && srv.transport == Transport::Stdio);
    let raw = fs::read_to_string(&s.paths().mcp).unwrap();
    assert!(
        !raw.contains("enabled") && !raw.contains("read_only"),
        "{raw}"
    );
}

#[test]
fn bad_mcp_json_stops_startup() {
    let (dir, s) = open();
    fs::write(&s.paths().mcp, "{").unwrap();
    assert!(
        Store::open(Paths::at(&dir.0))
            .unwrap_err()
            .to_string()
            .contains("mcp.json")
    );
}

#[test]
fn memory_is_kept_as_lines() {
    let (_dir, s) = open();
    assert!(s.memory().unwrap().is_empty());
    for n in [" one ", "two", "one"] {
        s.remember(n).unwrap();
    }
    let notes = s.memory().unwrap();
    assert_eq!(notes, ["one", "two"]);
    assert!(s.forget("nothing like it").is_err());
    s.forget(" two ").unwrap();
    assert_eq!(s.memory().unwrap(), ["one"]);
    s.remember("two").unwrap();
    assert!(s.remember("a\nb").is_err());
    assert!(s.remember(&"x".repeat(MAX_MEMORY_BYTES)).is_err());
    assert_eq!(
        s.set_memory(&strings(&["one"]), &[]),
        Err(Error::MemoryChanged)
    );
    assert_eq!(
        s.set_memory(&notes, &strings(&["two", " "])).unwrap(),
        ["two"]
    );
}

#[test]
fn memory_that_cannot_be_read_is_replaced() {
    let (_dir, s) = open();
    let path = s.paths().memory.clone();
    fs::write(&path, "x".repeat(MAX_MEMORY_BYTES + 1)).unwrap();
    assert!(s.memory().is_err());
    assert!(s.set_memory(&[], &strings(&["one"])).is_err());
    assert_eq!(s.replace_memory(&strings(&["one", " "])).unwrap(), ["one"]);
    assert_eq!(
        s.replace_memory(&strings(&["two"])),
        Err(Error::MemoryChanged)
    );
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(s.memory(), Err(Error::MemoryNotFile(_))));
    assert!(matches!(
        s.replace_memory(&strings(&["one"])),
        Err(Error::MemoryNotFile(_))
    ));
    fs::remove_dir(&path).unwrap();
    fs::write(&path, b"one\n\xff\n").unwrap();
    assert!(s.memory().is_err());
    assert_eq!(s.replace_memory(&strings(&["two"])).unwrap(), ["two"]);
}

/// A pipe is refused without being opened, which would wait for a writer.
#[test]
fn memory_is_not_read_from_a_pipe() {
    let (_dir, s) = open();
    let path = std::ffi::CString::new(s.paths().memory.as_str()).unwrap();
    // SAFETY: the path is a live C string.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    assert!(matches!(s.memory(), Err(Error::MemoryNotFile(_))));
}

/// A second holder is refused, whether it asks through this crate or flock(2)
/// on its own, and the lock ends with the value.
#[test]
fn a_directory_is_locked_once() {
    let dir = Temp::new();
    let held = lock_state(&dir.0).unwrap();
    let e = lock_state(&dir.0).unwrap_err().to_string();
    assert!(e.contains("already running on the state in"), "{e}");
    let sessions = lock_sessions(&dir.0).unwrap();
    assert!(
        lock_sessions(&dir.0)
            .unwrap_err()
            .to_string()
            .contains("sessions directory")
    );
    drop((held, sessions));
    lock_state(&dir.0).unwrap();
    assert!(lock_state(&dir.join("none")).is_err());
}

/// What Go's url.Parse and net.SplitHostPort answer for the same text.
#[test]
fn addresses() {
    for ok in [
        "http://h",
        "HTTPS://h:1/a%20b/",
        "http://[::1]:80/",
        "http://h:",
        "http://u:p@h/?%zz",
        "http://é.x",
        "http://:80",
        "http://[fe80::1%25en0]",
    ] {
        assert!(valid_address(ok).is_some(), "{ok}");
    }
    assert_eq!(
        valid_address("http://h/v1//").as_deref(),
        Some("http://h/v1")
    );
    for bad in [
        "",
        "h:80",
        "ftp://h",
        "http:h",
        "http:///x",
        "http://h:x",
        "http://a b",
        "http://h/%zz",
        "http://h/\n",
        "http://a:1:2",
        "http://[::1",
        "http://[x]/",
        "http://h%41",
        " http://h",
        "http://h/#%z",
    ] {
        assert!(valid_address(bad).is_none(), "{bad}");
    }
    for (s, ok) in [
        ("[::1]:65535", true),
        (":80", true),
        ("h:+80", true),
        ("a:b:1", false),
        ("[::1]", false),
        ("h:", false),
        ("[a]b:1", false),
        ("h]:1", false),
        ("h:-1", false),
    ] {
        assert_eq!(address::valid_listen(s), ok, "{s}");
    }
}
