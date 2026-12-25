use git::{Checkout, Commit, Error, HunkAction, Repo, available, lossy};
use protocol::{GitFile, GitHunk, GitHunkRef, GitState, GitStatus};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// Keeps the machine's own git configuration out of the tests, so signing or
/// hooks set there cannot reach them.
fn isolate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        assert!(available());
        // SAFETY: every test calls this before it reads the environment.
        unsafe {
            std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            std::env::set_var("GIT_CEILING_DIRECTORIES", std::env::temp_dir());
        }
    });
}

fn folder() -> (TempDir, PathBuf) {
    isolate();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    (tmp, dir)
}

fn new_repo() -> (TempDir, PathBuf) {
    let (tmp, dir) = folder();
    git_in(&dir, &["init", "-q", "-b", "main"]);
    git_in(&dir, &["config", "user.name", "Test"]);
    git_in(&dir, &["config", "user.email", "test@example.com"]);
    (tmp, dir)
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", lossy(&out.stderr));
    lossy(&out.stdout)
}

fn put(dir: &Path, name: &str, content: impl AsRef<[u8]>) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn get(dir: &Path, name: &str) -> String {
    lossy(&std::fs::read(dir.join(name)).unwrap())
}

fn first(dir: &Path) {
    git_in(dir, &["add", "."]);
    git_in(dir, &["commit", "-q", "-m", "First"]);
}

fn never() -> CancellationToken {
    CancellationToken::new()
}

async fn open(dir: &Path) -> Repo {
    Repo::open(&never(), dir).await.unwrap()
}

async fn status(r: &Repo) -> GitStatus {
    r.status(&never()).await.unwrap()
}

fn find<'a>(files: &'a [GitFile], path: &str) -> &'a GitFile {
    files
        .iter()
        .find(|f| f.path == path)
        .unwrap_or_else(|| panic!("no {path} in {files:?}"))
}

fn hunks(f: &GitFile) -> &[GitHunk] {
    f.hunks.as_deref().unwrap()
}

fn hunk_ref(path: &str, staged: bool, h: &GitHunk) -> GitHunkRef {
    GitHunkRef {
        path: path.into(),
        staged,
        old_start: h.old_start,
        old_lines: h.old_lines,
        new_start: h.new_start,
        new_lines: h.new_lines,
    }
}

/// A file long enough that changes at either end are two hunks.
fn twenty(edits: &[(usize, &str)]) -> String {
    (1..=20)
        .map(|i| match edits.iter().find(|(n, _)| *n == i) {
            Some((_, s)) => format!("{s}\n"),
            None => format!("line {}\n", (b'a' + i as u8 - 1) as char),
        })
        .collect()
}

#[tokio::test]
async fn open_outside_a_repository() {
    let (_tmp, dir) = folder();
    assert_eq!(
        Repo::open(&never(), &dir).await.unwrap_err(),
        Error::NotRepo
    );
    let gone = Repo::open(&never(), &dir.join("gone")).await.unwrap_err();
    let want = format!(
        "git rev-parse: chdir {}/gone: no such file or directory",
        dir.display()
    );
    assert_eq!(gone.to_string(), want);
}

#[tokio::test]
async fn status_groups_each_side() {
    let (_tmp, dir) = new_repo();
    put(&dir, "a.txt", twenty(&[]));
    put(&dir, "gone.txt", "bye\n");
    first(&dir);
    put(&dir, "a.txt", twenty(&[(2, "TWO"), (19, "NINETEEN")]));
    put(&dir, "new.txt", "fresh\nfile\n");
    put(&dir, "added.txt", "staged new\n");
    git_in(&dir, &["add", "added.txt"]);
    std::fs::remove_file(dir.join("gone.txt")).unwrap();

    let r = open(&dir).await;
    let st = status(&r).await;
    assert!(st.branch == "main" && !st.head.is_empty() && !st.detached);
    let f = find(&st.staged, "added.txt");
    assert_eq!((&f.state, f.added), (&GitState::New, 1));
    let a = find(&st.unstaged, "a.txt").clone();
    assert_eq!(
        (&a.state, a.added, a.removed, hunks(&a).len()),
        (&GitState::Changed, 2, 2, 2)
    );
    let f = find(&st.unstaged, "new.txt");
    assert_eq!((&f.state, f.added), (&GitState::Untracked, 2));
    let f = find(&st.unstaged, "gone.txt");
    assert_eq!((&f.state, f.removed), (&GitState::Deleted, 1));

    // Staging one hunk splits the file across both sides.
    let hunk = hunk_ref("a.txt", false, &hunks(&a)[0]);
    r.apply_hunk(&never(), &hunk, HunkAction::Stage)
        .await
        .unwrap();
    let st = status(&r).await;
    let staged = hunks(find(&st.staged, "a.txt"));
    assert_eq!(
        (staged.len(), hunks(find(&st.unstaged, "a.txt")).len()),
        (1, 1)
    );
    let text: Vec<&str> = staged[0].lines.iter().map(|l| l.text.as_str()).collect();
    assert!(text.contains(&"TWO") && !text.contains(&"NINETEEN"));

    // Unstaging it puts the file back on one side.
    let hunk = hunk_ref("a.txt", true, &staged[0]);
    r.apply_hunk(&never(), &hunk, HunkAction::Unstage)
        .await
        .unwrap();
    let st = status(&r).await;
    assert!(st.staged.iter().all(|f| f.path != "a.txt"));

    // Discarding the second hunk drops that change from the file on disk.
    let hunk = hunk_ref("a.txt", false, &hunks(find(&st.unstaged, "a.txt"))[1]);
    r.apply_hunk(&never(), &hunk, HunkAction::Discard)
        .await
        .unwrap();
    assert_eq!(get(&dir, "a.txt"), twenty(&[(2, "TWO")]));
}

/// A patch cut from a file with CRLF endings, or with text that is not UTF-8,
/// keeps the bytes git printed.
#[tokio::test]
async fn a_hunk_keeps_its_bytes() {
    let (_tmp, dir) = new_repo();
    put(&dir, "a.txt", b"one\r\ntwo\r\ncaf\xe9\r\n");
    first(&dir);
    put(&dir, "a.txt", b"one\r\n2\r\ncaf\xe9\r\n");
    let r = open(&dir).await;
    let st = status(&r).await;
    let hunk = hunk_ref("a.txt", false, &hunks(find(&st.unstaged, "a.txt"))[0]);
    r.apply_hunk(&never(), &hunk, HunkAction::Discard)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(dir.join("a.txt")).unwrap(),
        b"one\r\ntwo\r\ncaf\xe9\r\n"
    );
}

#[tokio::test]
async fn a_hunk_that_moved_is_refused() {
    let (_tmp, dir) = new_repo();
    put(&dir, "a.txt", twenty(&[]));
    first(&dir);
    put(&dir, "a.txt", twenty(&[(5, "FIVE")]));
    let r = open(&dir).await;
    let hunk = GitHunkRef {
        path: "a.txt".into(),
        old_start: 1,
        old_lines: 3,
        new_start: 1,
        new_lines: 3,
        ..Default::default()
    };
    let err = r
        .apply_hunk(&never(), &hunk, HunkAction::Stage)
        .await
        .unwrap_err();
    assert_eq!(err, Error::HunkMoved);
}

#[tokio::test]
async fn discard_deletes_an_untracked_file() {
    let (_tmp, dir) = new_repo();
    put(&dir, "keep.txt", "one\n");
    first(&dir);
    put(&dir, "keep.txt", "two\n");
    put(&dir, "scratch.txt", "temp\n");
    let r = open(&dir).await;
    r.discard(&never(), &["keep.txt".into(), "scratch.txt".into()])
        .await
        .unwrap();
    assert_eq!(get(&dir, "keep.txt"), "one\n");
    assert!(!dir.join("scratch.txt").exists());
    assert!(
        r.discard(&never(), &["../outside.txt".into()])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn commit_all_then_undo() {
    let (_tmp, dir) = new_repo();
    let r = open(&dir).await;
    let c = never();
    assert!(r.log(&c, 10).await.unwrap().is_empty());
    put(&dir, "a.txt", "one\n");
    r.unstage(&c, &["a.txt".into()]).await.unwrap();
    let all = |message: &str| Commit {
        message: message.into(),
        all: true,
        amend: false,
    };
    let first = r
        .commit(&c, &all("First commit\n\nWith a body."))
        .await
        .unwrap();
    put(&dir, "a.txt", "two\n");
    r.commit(&c, &all("Second")).await.unwrap();

    let log = r.log(&c, 10).await.unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!((log[0].subject.as_str(), log[0].pushed), ("Second", false));
    assert_eq!(
        (&log[1].short, log[1].body.as_str()),
        (&first, "With a body.")
    );
    let files = r.show(&c, &log[0].hash).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        (files[0].path.as_str(), files[0].added, files[0].removed),
        ("a.txt", 1, 1)
    );

    r.undo(&c).await.unwrap();
    let st = status(&r).await;
    assert_eq!(find(&st.staged, "a.txt").state, GitState::Changed);
    r.undo(&c).await.unwrap();
    assert!(
        r.subjects(&c, 1).await.is_empty(),
        "undoing the first commit left a HEAD"
    );
    let blank = Commit {
        message: "  ".into(),
        ..Default::default()
    };
    assert!(r.commit(&c, &blank).await.is_err());
}

#[tokio::test]
async fn project_below_the_top() {
    let (_tmp, dir) = new_repo();
    put(&dir, "outside.txt", "one\n");
    put(&dir, "app/inside.txt", twenty(&[]));
    first(&dir);
    put(&dir, "outside.txt", "two\n");
    put(&dir, "app/inside.txt", twenty(&[(3, "THREE")]));
    put(&dir, "app/new.txt", "x\n");

    let r = open(&dir.join("app")).await;
    assert_eq!(r.prefix, "app/");
    let st = status(&r).await;
    assert_eq!(st.unstaged.len(), 2);
    let hunk = hunk_ref(
        "inside.txt",
        false,
        &hunks(find(&st.unstaged, "inside.txt"))[0],
    );
    r.apply_hunk(&never(), &hunk, HunkAction::Stage)
        .await
        .unwrap();
    let inside = Commit {
        message: "Inside only".into(),
        all: true,
        amend: false,
    };
    r.commit(&never(), &inside).await.unwrap();
    let out = git_in(&dir, &["status", "--porcelain"]);
    assert!(
        out.contains(" M outside.txt") && !out.contains("app/"),
        "{out}"
    );
}

#[tokio::test]
async fn branches() {
    let (_tmp, dir) = new_repo();
    put(&dir, "a.txt", "one\n");
    first(&dir);
    let r = open(&dir).await;
    let c = never();
    let create = |b: &str| Checkout {
        branch: b.into(),
        create: true,
        ..Default::default()
    };
    r.checkout(&c, &create("feat/x")).await.unwrap();
    assert!(r.checkout(&c, &create("bad name")).await.is_err());
    put(&dir, "a.txt", "dirty\n");
    let back = Checkout {
        branch: "main".into(),
        stash: true,
        ..Default::default()
    };
    r.checkout(&c, &back).await.unwrap();
    assert_eq!(get(&dir, "a.txt"), "one\n");
    let b = r.branches(&c).await.unwrap();
    assert_eq!((b.local.len(), b.remote.unwrap().len()), (2, 0));
    assert!(b.local.iter().all(|b| b.current == (b.name == "main")));
    assert!(
        r.push(&c)
            .await
            .unwrap_err()
            .to_string()
            .contains("no remote")
    );
}

/// Stashing leaves nothing behind and popping brings all of it back, from the
/// top of the tree and from a folder inside it.
#[tokio::test]
async fn stash_takes_untracked_files() {
    for project in ["", "app"] {
        let (_tmp, dir) = new_repo();
        put(&dir, "a.txt", "one\n");
        put(&dir, "app/b.txt", "one\n");
        first(&dir);
        put(&dir, "a.txt", "two\n");
        put(&dir, "new.txt", "new\n");
        put(&dir, "app/dir/[x] new.txt", "new\n");
        let r = open(&dir.join(project)).await;
        r.stash(&never(), "").await.unwrap();
        assert_eq!(git_in(&dir, &["status", "--porcelain"]), "");
        git_in(&dir, &["stash", "pop", "-q"]);
        assert_eq!(get(&dir, "a.txt"), "two\n");
        assert_eq!(get(&dir, "new.txt"), "new\n");
        assert_eq!(get(&dir, "app/dir/[x] new.txt"), "new\n");
    }
}

/// An untracked link is shown as a link, and what it points to is never read,
/// in the status or in the patch a draft is made from.
#[tokio::test]
async fn an_untracked_link_is_not_followed() {
    let (_tmp, dir) = new_repo();
    let (_other, elsewhere) = folder();
    let secret = elsewhere.join("id_secret");
    std::fs::write(&secret, "PRIVATE KEY\n").unwrap();
    std::os::unix::fs::symlink(&secret, dir.join("key")).unwrap();
    put(&dir, "plain.txt", "ordinary\n");
    let r = open(&dir).await;
    let st = status(&r).await;
    let link = find(&st.unstaged, "key");
    assert!(link.link && hunks(link).is_empty());
    assert_eq!(find(&st.unstaged, "plain.txt").added, 1);
    let patch = r.patch(&never(), false).await.unwrap();
    assert!(!patch.contains("PRIVATE KEY"));
    assert!(patch.contains("b/key\nnew file mode 120000"));
    assert!(patch.contains(&format!("+{}\n", secret.display())));
    assert!(patch.contains("ordinary"));
}

/// A patch of untracked files whose names or link targets hold a newline or a
/// quote is read back by git as exactly those files.
#[tokio::test]
async fn an_untracked_patch_keeps_odd_names() {
    let (_tmp, dir) = new_repo();
    let (link, target) = ("two\nlines", "one\ntwo");
    std::os::unix::fs::symlink(target, dir.join(link)).unwrap();
    put(&dir, "quo\"te.txt", "plain\n");
    let patch = open(&dir).await.patch(&never(), false).await.unwrap();
    let (_tmp2, other) = new_repo();
    let (_tmp3, scratch) = folder();
    std::fs::write(scratch.join("p.diff"), patch).unwrap();
    git_in(&other, &["apply", scratch.join("p.diff").to_str().unwrap()]);
    assert_eq!(
        std::fs::read_link(other.join(link)).unwrap(),
        Path::new(target)
    );
    assert_eq!(get(&other, "quo\"te.txt"), "plain\n");
}

/// The patch of a new link matches what git itself writes for it, whether or
/// not the target ends in a newline.
#[tokio::test]
async fn a_link_patch_matches_git() {
    for target in ["elsewhere/target", "one\ntwo", "ends\n", "p\nq\n", "\n"] {
        let (_tmp, dir) = new_repo();
        std::os::unix::fs::symlink(target, dir.join("lnk")).unwrap();
        let patch = open(&dir).await.patch(&never(), false).await.unwrap();
        let args = ["diff", "--no-index", "/dev/null", "lnk"];
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
            .stdout;
        let out = lossy(&out);
        let want: String = out
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("index "))
            .collect();
        assert_eq!(patch, want, "{target:?}");
    }
}

#[tokio::test]
async fn cancelling_stops_the_command() {
    let (_tmp, dir) = new_repo();
    put(&dir, "a.txt", "one\n");
    git_in(&dir, &["add", "."]);
    put(&dir, ".git/hooks/pre-commit", "#!/bin/sh\nexec sleep 20\n");
    let hook = dir.join(".git/hooks/pre-commit");
    std::fs::set_permissions(hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let r = open(&dir).await;
    let cancel = never();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        stop.cancel();
    });
    let start = std::time::Instant::now();
    let req = Commit {
        message: "x".into(),
        ..Default::default()
    };
    let err = r.commit(&cancel, &req).await.unwrap_err();
    assert_eq!(err.to_string(), "git commit: signal: killed");
    assert!(start.elapsed().as_secs() < 5);
    let err = r.commit(&cancel, &req).await.unwrap_err();
    assert_eq!(err.to_string(), "git commit: context canceled");
}

/// Every answer for one scripted repository, compared with the bytes the Go
/// server gives for it.
#[tokio::test]
async fn answers_match_the_reference() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let golden = std::fs::read(format!("{data}/golden.json")).unwrap();
    let golden: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&golden).unwrap();
    let c = never();
    let mut compared = 0;
    for sub in ["", "app"] {
        let (_tmp, dir) = folder();
        let made = Command::new("sh")
            .arg(format!("{data}/repo.sh"))
            .arg(&dir)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", lossy(&made.stderr));
        let r = open(&dir.join("top").join(sub)).await;
        let mut check = |name: &str, got: String| {
            // Go writes an invalid byte as an escape, which reads back the same.
            let want = golden[&format!("{sub}:{name}")]
                .as_str()
                .unwrap()
                .replace("\\ufffd", "\u{fffd}");
            assert_eq!(
                got.replace(dir.to_str().unwrap(), "<dir>"),
                want,
                "{sub}:{name}"
            );
            compared += 1;
        };
        fn json<T: serde::Serialize>(v: Result<T, Error>) -> String {
            match v {
                Ok(v) => gojson::to_string(&v).unwrap(),
                Err(e) => gojson::to_string(&e.to_string()).unwrap(),
            }
        }
        check("status", json(r.status(&c).await));
        let log = r.log(&c, 10).await.unwrap();
        for (i, commit) in log.iter().enumerate() {
            check(&format!("show{i}"), json(r.show(&c, &commit.hash).await));
        }
        check("log", json(Ok(log)));
        check("branches", json(r.branches(&c).await));
        check("patch", json(r.patch(&c, false).await));
        check("patch_staged", json(r.patch(&c, true).await));
        check("subjects", json(Ok(r.subjects(&c, 5).await)));
        check("staged", json(Ok(r.has_staged(&c).await)));
        let to = |branch: &str| Checkout {
            branch: branch.into(),
            ..Default::default()
        };
        let make = |branch: &str| Checkout {
            create: true,
            ..to(branch)
        };
        check("err_checkout", json(r.checkout(&c, &to("side")).await));
        check("err_missing", json(r.checkout(&c, &to("nope")).await));
        check(
            "err_name",
            json(r.checkout(&c, &make("bad \"na\tme")).await),
        );
        let start = Checkout {
            start: "zz".into(),
            ..make("ok")
        };
        check("err_start", json(r.checkout(&c, &start).await));
        check("err_show", json(r.show(&c, "zz").await));
        check("err_discard", json(r.discard(&c, &["../x".into()]).await));
        check("err_message", json(r.commit(&c, &Commit::default()).await));
        check("err_pull", json(r.pull(&c).await));
        check("err_stage", json(r.stage(&c, &["nothere".into()]).await));
        r.push(&c).await.unwrap();
        let st = status(&r).await;
        let want: GitStatus =
            serde_json::from_str(golden[&format!("{sub}:pushed")].as_str().unwrap()).unwrap();
        assert_eq!(
            GitStatus {
                staged: vec![],
                unstaged: vec![],
                ..st
            },
            want
        );
        compared += 1;
    }
    assert_eq!(compared, golden.len());
}
