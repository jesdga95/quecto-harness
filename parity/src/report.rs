//! A side by side report that opens from disk.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::Result;

use crate::compare::{Grade, Outcome};

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn class(grade: Grade) -> &'static str {
    match grade {
        Grade::Pass => "p",
        Grade::Look => "l",
        Grade::Fail => "f",
    }
}

/// Writes `index.html` and `results.json` into `dir`. Pictures are expected at
/// `ref/`, `gpui/` and `diff/` under it.
pub fn write(dir: &Path, outcomes: &[Outcome], widths: &[u32]) -> Result<()> {
    let mut html = String::from(
        "<!doctype html><meta charset=utf-8><title>Parity report</title><style>\
         body{font:13px system-ui;margin:24px;background:#fff;color:#111}table{border-collapse:collapse;margin:8px 0}\
         td,th{border:1px solid #ddd;padding:3px 8px;text-align:left;vertical-align:top}.f{color:#c00;font-weight:600}.l{color:#a60;font-weight:600}.p{color:#070}\
         .row{display:flex;gap:8px;overflow-x:auto}figure{margin:0}img{border:1px solid #ccc;display:block}\
         details{margin:8px 0}summary{cursor:pointer}small{color:#666}</style>",
    );
    let count = |g: Grade| outcomes.iter().filter(|o| o.grade == g).count();
    let _ = write!(
        html,
        "<h1>{} fail, {} to look at, {} pass</h1><table><tr><th>Check<th>Fail<th>Look</tr>",
        count(Grade::Fail),
        count(Grade::Look),
        count(Grade::Pass)
    );
    let mut names: Vec<&str> = outcomes
        .iter()
        .flat_map(|o| o.checks.iter().map(|c| c.name))
        .collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let with = |g: Grade| {
            outcomes
                .iter()
                .filter(|o| o.checks.iter().any(|c| c.name == name && c.grade == g))
                .count()
        };
        let (failed, look) = (with(Grade::Fail), with(Grade::Look));
        let _ = write!(
            html,
            "<tr><td>{name}<td class={}>{failed}<td class={}>{look}</tr>",
            if failed > 0 { "f" } else { "p" },
            if look > 0 { "l" } else { "p" }
        );
    }
    html.push_str("</table>");
    for (o, width) in outcomes.iter().zip(widths) {
        let n = escape(&o.fixture);
        let _ = write!(
            html,
            "<details{}><summary><span class={}>{}</span> {n} <small>{:.2}% of pixels over 2 levels</small></summary><table><tr><th>Check<th>Limit<th>Measured<th>Worst</tr>",
            if o.grade == Grade::Fail { " open" } else { "" },
            class(o.grade),
            o.grade.word(),
            o.over2
        );
        for c in &o.checks {
            let _ = write!(
                html,
                "<tr><td class={}>{}<td>{}<td>{}<td>{}</tr>",
                class(c.grade),
                c.name,
                escape(&c.limit),
                escape(&c.measured),
                c.detail
                    .iter()
                    .map(|d| escape(d))
                    .collect::<Vec<_>>()
                    .join("<br>")
            );
        }
        html.push_str("</table>");
        if o.masks.is_empty() {
            html.push_str("<p><small>No region is masked</small>");
        } else {
            let _ = write!(
                html,
                "<p class=f>Masked regions: {}",
                escape(&o.masks.join("; "))
            );
        }
        html.push_str("<div class=row>");
        for (folder, title) in [
            ("ref", "Reference"),
            ("gpui", "GPUI"),
            ("diff", "Difference"),
        ] {
            let _ = write!(
                html,
                "<figure><figcaption>{title}</figcaption><a href=\"{folder}/{n}.png\"><img loading=lazy width={width} src=\"{folder}/{n}.png\"></a></figure>"
            );
        }
        html.push_str("</div></details>");
    }
    std::fs::write(dir.join("index.html"), html)?;
    std::fs::write(
        dir.join("results.json"),
        serde_json::to_string_pretty(outcomes)?,
    )?;
    Ok(())
}
