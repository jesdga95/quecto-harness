//! Every answer in testdata/golden.json and in the shared tables, compared.
//! TOOLS_GOLDEN names a larger file of the same shape to read instead.

use super::*;
use crate::bytes::{into_text, looks_binary};
use crate::truncate::{Collected, cut};
use serde_json::{Value, json};
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

static GOLDEN: LazyLock<Value> = LazyLock::new(|| match std::env::var("TOOLS_GOLDEN") {
    Ok(path) => serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(),
    Err(_) => serde_json::from_str(include_str!("../testdata/golden.json")).unwrap(),
});

fn table(name: &str) -> Value {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/tables");
    serde_json::from_slice(&std::fs::read(format!("{dir}/{name}.json")).unwrap()).unwrap()
}

fn base64(v: &Value) -> Vec<u8> {
    let digit = |b: u8| match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for b in v
        .as_str()
        .unwrap_or_default()
        .bytes()
        .filter(|b| *b != b'=')
    {
        acc = acc << 6 | u32::from(digit(b));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// Collects every row that differs, so one run shows them all.
#[derive(Default)]
struct Diffs(usize, Vec<String>);

impl Diffs {
    fn same(&mut self, what: impl std::fmt::Display, got: Value, want: &Value) {
        self.0 += 1;
        // A bad byte reads back from JSON as U+FFFD, which the rows hold.
        let read = |v: &Value| v.to_string().replace(gojson::BAD_BYTE, "\u{fffd}");
        let (got, want) = (read(&got), read(want));
        if got != want {
            self.1.push(format!("{what}\n   got {got}\n  want {want}"));
        }
    }

    fn done(self, name: &str) {
        println!("{name}: {} compared, {} differ", self.0, self.1.len());
        let shown: Vec<String> = self
            .1
            .iter()
            .take(25)
            .map(|d| d.chars().take(900).collect())
            .collect();
        assert!(
            self.1.is_empty(),
            "{} differ\n{}",
            self.1.len(),
            shown.join("\n")
        );
        assert!(self.0 > 0);
    }
}

#[test]
fn arguments() {
    let mut d = Diffs::default();
    let r = Runner {
        timeout: Duration::from_secs(5),
        max_timeout: Duration::from_secs(600),
        ..Runner::default()
    };
    for row in GOLDEN["args"].as_array().unwrap() {
        let raw = row["raw"].as_str().unwrap();
        let shell = args::decode::<RunShellArgs>("bash", raw);
        let edit = args::decode::<ReplaceInFileArgs>("edit", raw);
        let find = args::decode::<FindArgs>("grep", raw);
        let read = args::decode::<ReadFileArgs>("read", raw);
        fn error<T>(r: &Result<T, String>) -> &str {
            r.as_ref().err().map_or("", |e| e)
        }
        let errors = json!([error(&shell), error(&edit), error(&find), error(&read)]);
        d.same(raw, errors, &row["errors"]);
        if let Ok(a) = shell {
            let got = json!({"command": a.command, "description": a.description,
                "timeout_s": a.timeout_s, "background": a.background});
            d.same(raw, got, &row["shell"]);
        }
        if let Ok(a) = edit {
            use gostd::quote as q;
            let (path, old, new) = (q(&a.path), q(&a.old_string), q(&a.new_string));
            let mut got = format!("{path} {old} {new} {} {}", a.replace_all, a.edits.len());
            for e in &a.edits {
                got += &format!(
                    " {} {} {}",
                    q(&e.old_string),
                    q(&e.new_string),
                    e.replace_all
                );
            }
            d.same(raw, got.into(), &row["edit"]);
        }
        if let Ok(a) = find {
            d.same(
                raw,
                json!({"path": a.path, "name": a.name, "text": a.text}),
                &row["find"],
            );
        }
        if let Ok(a) = read {
            let got = json!({"path": a.path, "offset": a.offset, "limit": a.limit});
            d.same(raw, got, &row["read"]);
        }
        d.same(raw, r.shell_timeout(raw).as_secs().into(), &row["timeout"]);
        d.same(raw, r.shell_background(raw).into(), &row["background"]);
    }
    d.done("arguments");
}

#[test]
fn expressions() {
    let mut d = Diffs::default();
    let lines: Vec<String> = GOLDEN["regex"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| gostd::lossy(&base64(l)).into_owned())
        .collect();
    for row in GOLDEN["regex"]["rows"].as_array().unwrap() {
        let text = row[0].as_str().unwrap();
        let shown: String = text.chars().take(80).collect();
        d.same(&shown, re2::translate(text).is_some().into(), &row[1]);
        if row[2] == "panic" {
            continue;
        }
        let re = find::matcher(text);
        let hits: String = lines
            .iter()
            .map(|l| if re.is_match(l) { '1' } else { '0' })
            .collect();
        d.same(&shown, hits.into(), &row[2]);
    }
    d.done("expressions");
}

#[test]
fn file_names() {
    let mut d = Diffs::default();
    for row in GOLDEN["glob"].as_array().unwrap() {
        let got = glob::matches(row[0].as_str().unwrap(), row[1].as_str().unwrap());
        let got = json!([row[0], row[1], got == Ok(true), got.is_err()]);
        d.same("", got, row);
    }
    d.done("file names");
}

#[test]
fn bytes_and_cuts() {
    let mut d = Diffs::default();
    for row in GOLDEN["bytes"].as_array().unwrap() {
        let b = base64(&row[0]);
        let limit = row[3].as_u64().unwrap() as usize;
        let (one, one_cut) = cut(&b, limit);
        let mut kept = Collected::with_room(60);
        for _ in 0..3 {
            kept.push(&b);
        }
        let (two, two_cut) = kept.render(10 + limit % 4);
        let got = json!([
            row[0],
            sniff::content_type(&b),
            looks_binary(&b),
            limit,
            into_text(one),
            one_cut,
            two,
            two_cut,
            into_text(find::clip(&b))
        ]);
        d.same("", got, row);
    }
    for row in table("mime").as_array().unwrap() {
        let b = base64(&row["base64"]);
        let got = json!({"base64": row["base64"], "mime": content_type(&b),
            "image": looks_like_image(&b), "binary": looks_binary(&b)});
        d.same("mime", got, row);
    }
    let t = table("truncation");
    for row in t["truncate"].as_array().unwrap() {
        let limit = row["limit"].as_u64().unwrap() as usize;
        let got = truncate(row["writes"][0].as_str().unwrap(), limit);
        d.same(
            "truncate",
            json!([got.0, got.1]),
            &json!([row["output"], row["cut"]]),
        );
    }
    for row in t["output_buffer"].as_array().unwrap() {
        let limit = row["limit"].as_u64().unwrap() as usize;
        let mut kept = Collected::new(limit, None);
        for w in row["writes"].as_array().unwrap() {
            kept.push(w.as_str().unwrap().as_bytes());
        }
        let got = kept.render(limit);
        d.same(
            "buffer",
            json!([got.0, got.1]),
            &json!([row["output"], row["cut"]]),
        );
    }
    d.done("bytes");
}

fn offer_named(name: &str) -> Offer {
    let schema = r#"{"type":"object","properties":{"z":{},"a":{}}}"#.to_owned();
    if name == "nothing_optional" {
        return Offer {
            set: "full".into(),
            mode: "execute".into(),
            ..Offer::default()
        };
    }
    let (set, mode) = name.split_once('_').unwrap();
    Offer {
        set: set.into(),
        mode: mode.into(),
        custom: ["bash", "processes", "read"].map(str::to_owned).into(),
        ask: true,
        agents: true,
        message: true,
        search: true,
        schedule: true,
        mcp: vec![Offered {
            wire: "mcp__s__t".into(),
            server: "s".into(),
            tool: "t".into(),
            description: "d <&>".into(),
            schema: serde_json::value::RawValue::from_string(schema)
                .unwrap()
                .into(),
            read_only: true,
        }],
    }
}

#[test]
fn tool_schemas() {
    let mut d = Diffs::default();
    let t = table("tool_schemas");
    for row in t["offers"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let offer = offer_named(name);
        let sent = schemas(&offer);
        let names: Vec<&str> = sent.iter().map(|t| t.function.name.as_str()).collect();
        let run: Vec<&str> = names.iter().copied().filter(|n| offer.in_mode(n)).collect();
        d.same(
            name,
            gojson::to_string(&sent).unwrap().into(),
            &row["bytes"],
        );
        d.same(name, json!(names), &row["tools"]);
        d.same(name, json!(run), &row["runs_in_mode"]);
    }
    for (wanted, want) in t["pick"].as_object().unwrap() {
        let wanted: Vec<String> = wanted
            .split(',')
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
        let got = match pick(&wanted) {
            Ok(names) => json!([names, ""]),
            Err(e) => json!([null, e]),
        };
        d.same("pick", got, want);
    }
    for row in GOLDEN["params"].as_array().unwrap() {
        let got = serde_json::to_value(debug::params(row[0].as_str().unwrap())).unwrap();
        d.same("params", got, &row[1]);
    }
    d.done("schemas");
}

#[test]
fn path_guard() {
    let t = table("path_guard");
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    for dir in ["project/.state/spill", "project/sub", "outside"] {
        std::fs::create_dir_all(format!("{root}/{dir}")).unwrap();
    }
    for file in ["project/.state/token", "project/a", "outside/o"] {
        std::fs::write(format!("{root}/{file}"), "x").unwrap();
    }
    for (from, to) in t["links"].as_object().unwrap() {
        let to = to.as_str().unwrap().replace("<root>", &root);
        std::os::unix::fs::symlink(to, format!("{root}/{from}")).unwrap();
    }
    let mut r = Runner::new(&format!("{root}/project"), &Config::default()).unwrap();
    r.hide(&format!("{root}/project/.state"));
    // Whether this file system tells letter case apart.
    let folds = std::fs::metadata(format!("{root}/PROJECT")).is_ok();
    let mut d = Diffs::default();
    for row in t["rows"].as_array().unwrap() {
        if row.get("go_fails_on").is_some() && !folds {
            continue;
        }
        let arg = row["arg"].as_str().unwrap();
        let input = arg.replace("<root>", &root);
        let mut got = json!({"arg": arg, "outside": r.outside(&input)});
        match r.resolve(&input) {
            Ok(p) => got["resolved"] = p.replace(&root, "<root>").into(),
            Err(e) => got["error"] = e.replace(&root, "<root>").into(),
        }
        let mut want = row.clone();
        want.as_object_mut().unwrap().remove("go_fails_on");
        d.same(arg, got, &want);
    }
    d.done("path guard");
}

/// Runs every step on one tree, then reads the tree the steps left.
#[tokio::test]
async fn a_whole_session() {
    let mut d = Diffs::default();
    let files = &GOLDEN["files"];
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let base = format!("{root}/p");
    for (name, content) in files["files"].as_object().unwrap() {
        let path = format!("{base}/{name}");
        std::fs::create_dir_all(gostd::path::dir(&path)).unwrap();
        std::fs::write(path, base64(content)).unwrap();
    }
    std::fs::create_dir(format!("{root}/out")).unwrap();
    std::fs::write(format!("{root}/out/o.txt"), "needle out\nchat-line\n").unwrap();
    for (from, to) in files["links"].as_object().unwrap() {
        std::os::unix::fs::symlink(to.as_str().unwrap(), format!("{base}/{from}")).unwrap();
    }
    let cfg = Config {
        output_limit_bytes: 3000,
        shell: "/bin/sh".into(),
        ..Config::default()
    };
    let mut r = Runner::new(&base, &cfg).unwrap();
    r.hide(&format!("{base}/.state"));
    r.spill_to(&format!("{base}/.state/spill"));
    r.seen = Some(Arc::default());

    let saved = regex::Regex::new(r"bash-\d+\.txt").unwrap();
    let short = |s: &str| {
        saved
            .replace_all(&s.replace(&root, "<root>"), "bash-N.txt")
            .into_owned()
    };
    let cancel = CancellationToken::new();
    for step in files["steps"].as_array().unwrap() {
        let raw = step["args"].as_str().unwrap();
        let tool = step["tool"].as_str().unwrap();
        let result = match tool {
            "read" => r.read_file(raw),
            "read_image" => r.read_image(raw),
            "write" => r.write_file(raw),
            "edit" => r.replace_in_file(raw),
            "grep" => r.find(&cancel, raw),
            _ => r.run_shell(&cancel, raw).await,
        };
        let (o, error) = match result {
            Ok(o) => (o, String::new()),
            Err(e) => (Outcome::default(), e),
        };
        let mut got = json!({"tool": tool, "args": raw, "output": short(&o.output),
            "error": short(&error), "truncated": o.truncated, "bytes": o.bytes,
            "meta": o.meta, "exit": o.exit_code});
        // The length of the folder's own name is part of these.
        if short(&o.output).contains("<root>") {
            got["bytes"] = step["bytes"].clone();
        }
        if let Some(i) = o.image {
            got["image"] = json!([short(&i.abs), i.path, i.mime, i.bytes]);
        }
        d.same(raw, got, step);
    }

    for row in GOLDEN["views"].as_array().unwrap() {
        let p = row["path"].as_str().unwrap();
        // The name each refusal goes by, and the path it is about.
        let split = |e: ViewError| match e {
            ViewError::Outside => (String::new(), "outside the project".to_owned()),
            ViewError::Missing(p) => (p, "no such file".to_owned()),
            ViewError::Folder(p) => (p, "a folder".to_owned()),
            ViewError::NotFolder(p) => (p, "not a folder".to_owned()),
            ViewError::Other(e) => (String::new(), e),
        };
        let (rel, entries, list_error) = match list_dir(&base, p) {
            Ok((rel, mut list)) => {
                list.truncate(40);
                (rel, serde_json::to_value(list).unwrap(), String::new())
            }
            Err(e) => {
                let (rel, e) = split(e);
                (rel, Value::Null, e)
            }
        };
        d.same(
            p,
            json!([entries, list_error]),
            &json!([row["entries"], row["list_error"]]),
        );
        if !list_error.starts_with("read ") {
            d.same(p, rel.into(), &row["rel"]);
        }
        let want = &row["view"];
        match view_file(&base, p, 20000) {
            Ok(v) => {
                let got = json!({"Abs": short(&v.abs), "Path": v.path, "Kind": v.kind,
                    "Mime": v.mime, "Bytes": v.bytes, "Content": v.content});
                d.same(p, got, want);
            }
            Err(e) => {
                let (path, e) = split(e);
                d.same(p, e.clone().into(), &row["view_error"]);
                if !e.starts_with("read ") {
                    d.same(p, path.into(), &want["Path"]);
                }
            }
        }
        match locate(&base, p) {
            Ok((abs, rel)) => {
                d.same(
                    p,
                    json!([short(&abs), rel, ""]),
                    &json!([row["abs"], row["locate_rel"], row["locate_error"]]),
                );
            }
            Err(e) => d.same(p, split(e).1.into(), &row["locate_error"]),
        }
    }
    for row in GOLDEN["find_files"].as_array().unwrap() {
        let got = find_files(&base, row[0].as_str().unwrap(), 12).unwrap();
        d.same("find files", json!([row[0], got, ""]), row);
    }
    for row in GOLDEN["attach"].as_array().unwrap() {
        let path = row[0].as_str().unwrap();
        let got = match read_attachment(&path.replace("<root>", &root)) {
            Ok(a) => json!([path, a.kind, a.mime, a.content, a.bytes, ""]),
            Err(e) => json!([path, "", "", "", 0, short(&e)]),
        };
        d.same(path, got, row);
    }
    d.done("session");
}
