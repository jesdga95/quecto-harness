use super::*;
use serde_json::Value;

#[test]
fn matches_the_table() {
    let raw = include_str!("../../../../conformance/tables/diff.json");
    let rows: Vec<Value> = serde_json::from_str(raw).unwrap();
    assert!(rows.len() >= 20);
    for row in &rows {
        let text = |k: &str| row[k].as_str().unwrap();
        let got = compute(
            text("Old"),
            text("New"),
            row["Max"].as_u64().unwrap() as usize,
        );
        let got: Value = serde_json::from_str(&gojson::to_string(&got).unwrap()).unwrap();
        assert_eq!(got, row["Result"], "{} -> {}", row["Old"], row["New"]);
    }
}

/// Compares with the output of the Go package over generated inputs, one JSON
/// object a line in the file DIFF_ROWS names.
#[test]
#[ignore = "needs rows written by the Go package"]
fn matches_generated_rows() {
    #[derive(serde::Deserialize)]
    struct Row<'a> {
        old: String,
        new: String,
        max: usize,
        #[serde(borrow)]
        result: &'a serde_json::value::RawValue,
    }
    let raw = std::fs::read_to_string(std::env::var("DIFF_ROWS").unwrap()).unwrap();
    let (mut n, mut wrong) = (0, Vec::new());
    for line in raw.lines() {
        let row: Row = serde_json::from_str(line).unwrap();
        let got = gojson::to_string(&compute(&row.old, &row.new, row.max)).unwrap();
        if got != row.result.get() {
            wrong.push((got, row));
        }
        n += 1;
    }
    println!("{} of {n} rows match", n - wrong.len());
    if let Some((got, row)) = wrong.iter().min_by_key(|(_, r)| r.old.len() + r.new.len()) {
        assert_eq!(got, row.result.get(), "{:?} -> {:?}", row.old, row.new);
    }
    assert!(n > 0);
}

#[test]
fn identical() {
    let r = compute("a\nb\n", "a\nb\n", 0);
    assert!(r.identical);
    assert_eq!((r.hunks.len(), r.added, r.removed), (0, 0, 0));
}

#[test]
fn counts() {
    for (name, old, new, added, removed) in [
        ("insert", "a\nb\n", "a\nx\nb\n", 1, 0),
        ("delete", "a\nb\nc\n", "a\nc\n", 0, 1),
        ("replace", "a\nb\nc\n", "a\nx\nc\n", 1, 1),
        ("from empty", "", "a\nb\n", 2, 0),
        ("to empty", "a\nb\n", "", 0, 2),
        ("no trailing newline", "a\nb", "a\nc", 1, 1),
    ] {
        let r = compute(old, new, 0);
        assert_eq!((r.added, r.removed), (added, removed), "{name}");
        assert!(!r.identical, "{name}");
        assert_eq!(r.omitted, 0, "{name}");
    }
}

#[test]
fn lines_carry_no_sign() {
    let r = compute("keep\nold\n", "keep\nnew\n", 0);
    assert_eq!(r.hunks.len(), 1);
    let line = |kind, text: &str| Line {
        kind,
        text: text.to_owned(),
    };
    assert_eq!(
        r.hunks[0].lines,
        [
            line(Kind::Context, "keep"),
            line(Kind::Removed, "old"),
            line(Kind::Added, "new")
        ]
    );
}

#[test]
fn the_cap_keeps_the_counts_true() {
    let r = compute(&"old line\n".repeat(200), &"new line\n".repeat(200), 50);
    assert_eq!((r.added, r.removed), (200, 200));
    assert_eq!(r.hunks.iter().map(|h| h.lines.len()).sum::<usize>(), 50);
    assert_eq!(r.omitted, 350);
}

#[test]
fn hunk_positions() {
    let old: String = (1..=20).map(|i| format!("{i}\n")).collect();
    let new = old.replacen("3\n", "x\n", 1).replacen("18\n", "y\n", 1);
    let r = compute(&old, &new, 0);
    assert_eq!(r.hunks.len(), 2);
    assert!(r.hunks[0].old_start < r.hunks[1].old_start);
    assert!(r.hunks[0].old_start >= 1);
}

#[test]
fn hunk_section() {
    let old = format!(
        "package tools\n\nfunc (p *Proc) pump() {{\n{}}}\n",
        "\tstep()\n".repeat(20)
    );
    let new = old.replacen("\tstep()\n\tstep()\n}", "\tstep()\n\tdone()\n}", 1);
    let r = compute(&old, &new, 0);
    assert_eq!(r.hunks.len(), 1);
    assert_eq!(r.hunks[0].section, "func (p *Proc) pump() {");
    // A change at the top of a file has nothing above it to name.
    assert_eq!(compute("a\nb\n", "x\nb\n", 0).hunks[0].section, "");
}
