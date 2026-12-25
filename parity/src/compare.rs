//! Each limit checked on its own and graded: pass, look (a small difference for
//! a person to judge) or fail (one a person would notice). A check that could
//! not be made fails.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};

use image::{Rgb, RgbImage};
use serde::Serialize;

use crate::dump::{Dump, Line, Mark};

/// Box edges and baselines, in logical pixels: "about 1 px", with the rounding
/// of one device pixel on top.
const EDGE: f32 = 1.25;
/// A box or line this far from its place has visibly moved.
const MOVED: f32 = 4.0;
/// Baselines closer than this belong to neighbouring lines.
const NEXT_LINE: f32 = 40.0;
/// The height of a column of text, as a fraction of the reference's.
const HEIGHT: f32 = 0.01;
/// A column this far off in height is noticed.
const HEIGHT_FAIL: f32 = 8.0;
/// Colour differences in levels per channel: not seen, and clearly wrong.
const SAME: u8 = 2;
const WRONG: u8 = 8;
/// Device pixels of one colour fault before it is more than a speck.
const PATCH: usize = 400;
/// Text weight, as a fraction of the reference's ink.
const WEIGHT: f64 = 0.10;
/// The mean colour of a small tile may differ by this much before something is
/// taken to be moved, and by more before it is taken to be missing.
const TILE: f64 = 10.0;
const TILE_FAIL: f64 = 32.0;
/// Marks no larger than this are checked for having been painted at all.
const SMALL: f32 = 64.0;
const INK: f64 = 5_000.0;
/// A line this long is prose, which may wrap differently.
const PROSE: usize = 50;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    #[default]
    Pass,
    Look,
    Fail,
}

impl Grade {
    pub fn word(self) -> &'static str {
        match self {
            Grade::Pass => "Pass",
            Grade::Look => "Look",
            Grade::Fail => "Fail",
        }
    }
    /// Look above `look`, fail above `fail`.
    fn of(value: f64, look: f64, fail: f64) -> Grade {
        if value > fail {
            Grade::Fail
        } else if value > look {
            Grade::Look
        } else {
            Grade::Pass
        }
    }
}

#[derive(Serialize)]
pub struct Check {
    pub name: &'static str,
    pub limit: String,
    pub grade: Grade,
    pub measured: String,
    /// The worst offenders, first first.
    pub detail: Vec<String>,
}

#[derive(Serialize)]
pub struct Outcome {
    pub fixture: String,
    pub grade: Grade,
    pub checks: Vec<Check>,
    pub masks: Vec<String>,
    /// Share of pixels more than 2 levels apart. Reported, not a limit.
    pub over2: f64,
}

/// Faults as grade, size and description.
type Faults = Vec<(Grade, f64, String)>;

fn check(name: &'static str, limit: &str, mut bad: Faults, measured: String) -> Check {
    bad.retain(|b| b.0 != Grade::Pass);
    bad.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    let grade = bad.first().map_or(Grade::Pass, |b| b.0);
    Check {
        name,
        limit: limit.into(),
        grade,
        measured: format!("{measured}; {} to see", bad.len()),
        detail: bad.into_iter().take(12).map(|b| b.2).collect(),
    }
}

fn not_made(name: &'static str, limit: &str, why: &str) -> Check {
    Check {
        name,
        limit: limit.into(),
        grade: Grade::Fail,
        measured: why.into(),
        detail: vec![],
    }
}

// Text segments that sit side by side are one visual line. Both sides are
// joined the same way, so how each splits its runs does not matter.
fn join(lines: &[Line]) -> Vec<Line> {
    let mut sorted = lines.to_vec();
    sorted.sort_by(|a, b| a.base.total_cmp(&b.base).then(a.x.total_cmp(&b.x)));
    let mut rows: Vec<Vec<Line>> = vec![];
    for line in sorted {
        match rows.last_mut() {
            Some(row) if (line.base - row[0].base).abs() <= 1.75 => row.push(line),
            _ => rows.push(vec![line]),
        }
    }
    let mut out = vec![];
    for mut row in rows {
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut parts = row.into_iter();
        let Some(mut current) = parts.next() else {
            continue;
        };
        let mut widest = current.w;
        for next in parts {
            let gap = next.x - (current.x + current.w);
            if (-4.0..=12.0).contains(&gap) {
                current.text.push_str(&next.text);
                current.w = (next.x + next.w - current.x).max(current.w);
                current.trunc |= next.trunc;
                // The longest run speaks for the line's style and baseline.
                if next.w > widest {
                    widest = next.w;
                    (current.base, current.size, current.style) =
                        (next.base, next.size, next.style);
                }
            } else {
                out.push(std::mem::replace(&mut current, next));
                widest = current.w;
            }
        }
        out.push(current);
    }
    out
}

fn key(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Pairs lines with the same text, nearest first, and returns the leftovers.
fn pair<'a>(
    reference: &'a [Line],
    candidate: &'a [Line],
) -> (Vec<(&'a Line, &'a Line)>, Vec<&'a Line>, Vec<&'a Line>) {
    let same = |r: &Line, c: &Line| {
        let (a, b) = (key(&r.text), key(&c.text));
        a == b
            || b.strip_suffix('…').is_some_and(|b| a.starts_with(b))
            || (r.trunc && a.starts_with(b.trim_end_matches('…')) && b.len() > 1)
    };
    let mut pairs = vec![];
    for (i, r) in reference.iter().enumerate() {
        for (j, c) in candidate.iter().enumerate() {
            if same(r, c) {
                pairs.push(((r.base - c.base).abs() + (r.x - c.x).abs(), i, j));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut taken_r = vec![false; reference.len()];
    let mut taken_c = vec![false; candidate.len()];
    let mut matched = vec![];
    for (_, i, j) in pairs {
        if !taken_r[i] && !taken_c[j] {
            (taken_r[i], taken_c[j]) = (true, true);
            matched.push((&reference[i], &candidate[j]));
        }
    }
    let rest = |all: &'a [Line], taken: &[bool]| {
        all.iter()
            .zip(taken)
            .filter(|(_, t)| !**t)
            .map(|(l, _)| l)
            .collect()
    };
    (
        matched,
        rest(reference, &taken_r),
        rest(candidate, &taken_c),
    )
}

fn short(text: &str) -> String {
    text.chars().take(48).collect()
}

// Lines that could not be paired one to one. The same characters split another
// way are a different wrap; anything else is missing or wrong text.
fn breaks(reference: &[&Line], candidate: &[&Line]) -> Faults {
    let row = |all: &[&Line], base: f32| {
        let mut row: Vec<&&Line> = all
            .iter()
            .filter(|l| (l.base - base).abs() <= EDGE)
            .collect();
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        row.iter().map(|l| key(&l.text)).collect::<String>()
    };
    // Separators drawn as text on one side only say nothing.
    let letters = |all: &[&Line]| {
        let mut out: Vec<char> = all
            .iter()
            .flat_map(|l| l.text.chars())
            .filter(|c| c.is_alphanumeric())
            .collect();
        out.sort_unstable();
        out
    };
    let split_only = |l: &&&Line, other: &[&Line], own: &[&Line]| {
        let (a, b) = (row(own, l.base), row(other, l.base));
        !a.is_empty() && a == b
    };
    let missing: Vec<&Line> = reference
        .iter()
        .filter(|l| !split_only(l, candidate, reference))
        .copied()
        .collect();
    let extra: Vec<&Line> = candidate
        .iter()
        .filter(|l| !split_only(l, reference, candidate))
        .copied()
        .collect();
    let same_text = letters(&missing) == letters(&extra);
    let prose = missing
        .iter()
        .chain(&extra)
        .any(|l| l.text.chars().count() >= PROSE);
    let grade = if same_text && prose {
        Grade::Look
    } else {
        Grade::Fail
    };
    let say = |who: &str, l: &Line| {
        format!(
            "{who} only, at {:.0},{:.0}: \"{}\"",
            l.x,
            l.base,
            short(&l.text)
        )
    };
    (missing.iter().map(|l| (grade, 1.0, say("Reference", l))))
        .chain(extra.iter().map(|l| (grade, 0.0, say("GPUI", l))))
        .collect()
}

fn geometry(reference: &Dump, candidate: &Dump, checks: &mut Vec<Check>) {
    let limit = "about 1 px";
    // Matched lines by column: reference and candidate baselines.
    let mut stacks: BTreeMap<i32, Vec<(f32, f32, String)>> = BTreeMap::new();
    let graded = |d: f32| Grade::of(d as f64, EDGE as f64, MOVED as f64);

    let mut bad = vec![];
    let mut worst = 0.0f32;
    let mut free: Vec<&Mark> = candidate.marks.iter().collect();
    for mark in &reference.marks {
        let Some(other) = take_nearest(&mut free, mark) else {
            bad.push((Grade::Fail, f64::MAX, format!("{}: Not drawn", mark.name)));
            continue;
        };
        let [x, y, w, h] = mark.rect;
        let [cx, cy, cw, ch] = other.rect;
        let d = [cx - x, cy - y, cx + cw - x - w, cy + ch - y - h];
        let most = d.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        worst = worst.max(most);
        bad.push((
            graded(most),
            most as f64,
            format!(
                "{}: left {:+.2}, top {:+.2}, right {:+.2}, bottom {:+.2}",
                mark.name, d[0], d[1], d[2], d[3]
            ),
        ));
    }
    checks.push(if reference.marks.is_empty() {
        check(
            "box edges",
            limit,
            vec![],
            "the reference names no element".into(),
        )
    } else {
        check(
            "box edges",
            limit,
            bad,
            format!("{} named, worst {worst:.2} px", reference.marks.len()),
        )
    });

    if !candidate.has_lines {
        for name in ["baselines", "line breaks"] {
            checks.push(not_made(
                name,
                limit,
                "Not measured: the capture has no painted text",
            ));
        }
    } else {
        let (ours, theirs) = (join(&reference.lines), join(&candidate.lines));
        let (matched, missing, extra) = pair(&ours, &theirs);
        let mut bad = vec![];
        let mut worst = 0.0f32;
        for (r, c) in &matched {
            let (dx, dy) = (c.x - r.x, c.base - r.base);
            let most = dx.abs().max(dy.abs());
            worst = worst.max(most);
            bad.push((
                graded(most),
                most as f64,
                format!("\"{}\": x {dx:+.2}, baseline {dy:+.2}", short(&r.text)),
            ));
            stacks.entry((r.x / 4.0).round() as i32).or_default().push((
                r.base,
                c.base,
                short(&r.text),
            ));
        }
        checks.push(check(
            "baselines",
            limit,
            bad,
            format!("{} lines matched, worst {worst:.2} px", matched.len()),
        ));
        let measured = format!("{} reference lines, {} GPUI", ours.len(), theirs.len());
        checks.push(check(
            "line breaks",
            "same in controls and labels",
            breaks(&missing, &extra),
            measured,
        ));
    }

    let mut bad = vec![];
    let mut worst = 0.0f32;
    for stack in stacks.values_mut() {
        stack.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (Some(first), Some(last)) = (stack.first(), stack.last()) else {
            continue;
        };
        let span = last.0 - first.0;
        if stack.len() < 2 || span < 1.0 {
            continue;
        }
        let d = (last.1 - first.1) - span;
        worst = worst.max(d.abs());
        let allowed = (span * HEIGHT).max(EDGE);
        let grade = Grade::of(
            d.abs() as f64,
            allowed as f64,
            allowed.max(HEIGHT_FAIL) as f64,
        );
        bad.push((
            grade,
            d.abs() as f64,
            format!(
                "{d:+.2} px over {span:.0} px, from \"{}\" to \"{}\"",
                first.2, last.2
            ),
        ));
        // A wrong line height in one block can average out over a whole column.
        for pair in stack.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let d = (b.1 - a.1) - (b.0 - a.0);
            if b.0 - a.0 <= NEXT_LINE && d.abs() > EDGE {
                bad.push((
                    Grade::Look,
                    d.abs() as f64,
                    format!(
                        "{d:+.2} px per line between \"{}\" and \"{}\" (y {:.0})",
                        a.2, b.2, b.0
                    ),
                ));
            }
        }
    }
    checks.push(check(
        "height down the page",
        "within 1%",
        bad,
        format!("worst {worst:.2} px"),
    ));
}

struct Picture<'a> {
    image: &'a RgbImage,
    w: i64,
    h: i64,
}

impl Picture<'_> {
    fn at(&self, x: i64, y: i64) -> [u8; 3] {
        self.image
            .get_pixel(x.clamp(0, self.w - 1) as u32, y.clamp(0, self.h - 1) as u32)
            .0
    }
    /// The largest channel range in the square of this radius.
    fn spread(&self, x: i64, y: i64, r: i64) -> u8 {
        let (mut low, mut high) = ([255u8; 3], [0u8; 3]);
        for dy in -r..=r {
            for dx in -r..=r {
                let p = self.at(x + dx, y + dy);
                for i in 0..3 {
                    low[i] = low[i].min(p[i]);
                    high[i] = high[i].max(p[i]);
                }
            }
        }
        (0..3).map(|i| high[i] - low[i]).max().unwrap_or(0)
    }
}

fn apart(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// Device pixel rectangles.
#[derive(Clone, Copy)]
struct Area {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Area {
    fn new(rect: [f32; 4], grow: f32, scale: f32, w: i64, h: i64) -> Self {
        let [x, y, rw, rh] = rect;
        let px = |v: f32| (v * scale).round() as i64;
        Area {
            x0: px(x - grow).max(0),
            y0: px(y - grow).max(0),
            x1: px(x + rw + grow).min(w),
            y1: px(y + rh + grow).min(h),
        }
    }
}

fn mask(width: i64, height: i64, areas: impl Iterator<Item = Area>) -> Vec<bool> {
    let mut out = vec![false; (width * height) as usize];
    for a in areas {
        for y in a.y0..a.y1 {
            for x in a.x0..a.x1 {
                out[(y * width + x) as usize] = true;
            }
        }
    }
    out
}

// Failing pixels grouped into 32 px tiles, so the report can say where.
fn places(points: &[(i64, i64, u8)], scale: f32) -> Vec<(f64, String)> {
    let mut tiles: BTreeMap<(i64, i64), (usize, u8)> = BTreeMap::new();
    for &(x, y, d) in points {
        let t = tiles.entry((y / 32, x / 32)).or_default();
        (t.0, t.1) = (t.0 + 1, t.1.max(d));
    }
    tiles
        .into_iter()
        .map(|((ty, tx), (n, d))| {
            (
                n as f64,
                format!(
                    "near {:.0},{:.0}: {n} px, up to {d} levels",
                    (tx * 32 + 16) as f32 / scale,
                    (ty * 32 + 16) as f32 / scale
                ),
            )
        })
        .collect()
}

/// The closest the candidate comes to a reference colour within a logical
/// pixel, so that a small shift is not read as a wrong colour.
fn nearest(want: [u8; 3], c: &Picture, x: i64, y: i64) -> u8 {
    let mut best = apart(want, c.at(x, y));
    if best > SAME {
        for dy in -2..=2 {
            for dx in -2..=2 {
                best = best.min(apart(want, c.at(x + dx, y + dy)));
            }
        }
    }
    best
}

fn colours(reference: &Dump, r: &Picture, c: &Picture, masked: &[bool], checks: &mut Vec<Check>) {
    let (w, h, scale) = (r.w, r.h, reference.scale);
    let area = |rect, grow| Area::new(rect, grow, scale, w, h);
    let soft = mask(
        w,
        h,
        reference
            .elements
            .iter()
            .filter(|e| e.soft > 0.0)
            .map(|e| area(e.rect, e.soft)),
    );
    let text = mask(
        w,
        h,
        reference
            .lines
            .iter()
            .map(|l| area([l.x, l.base - l.size, l.w, l.size * 1.3], 1.0)),
    );

    let (mut flat_bad, mut soft_bad) = (vec![], vec![]);
    let (mut flat_n, mut soft_n, mut soft_worst) = (0usize, 0usize, 0u8);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if masked[i] {
                continue;
            }
            if soft[i] {
                // Only smooth paint says anything about a gradient or shadow.
                if !text[i] && r.spread(x, y, 1) <= 3 {
                    soft_n += 1;
                    let d = apart(r.at(x, y), c.at(x, y));
                    soft_worst = soft_worst.max(d);
                    if d > WRONG {
                        soft_bad.push((x, y, d));
                    }
                }
            } else if r.spread(x, y, 2) == 0 {
                flat_n += 1;
                let d = nearest(r.at(x, y), c, x, y);
                if d > SAME {
                    flat_bad.push((x, y, d));
                }
            }
        }
    }

    let n = flat_bad.len();
    let wrong = flat_bad.iter().filter(|p| p.2 > WRONG).count();
    let flat = if wrong > PATCH {
        Grade::Fail
    } else if n > PATCH {
        Grade::Look
    } else {
        Grade::Pass
    };
    let bad = places(&flat_bad, scale)
        .into_iter()
        .map(|(n, d)| (flat, n, d))
        .collect();
    checks.push(check(
        "flat colours",
        "the same colour",
        bad,
        format!("{flat_n} flat pixels, {n} off, {wrong} by more than {WRONG}"),
    ));

    // Soft paint is judged by eye, so it only asks for a look, unless a glow or
    // shadow is plainly absent.
    let n = soft_bad.len();
    let gone = soft_bad.iter().filter(|p| p.2 > 32).count();
    let grade = if gone > 5 * PATCH {
        Grade::Fail
    } else if n > PATCH {
        Grade::Look
    } else {
        Grade::Pass
    };
    let bad = places(&soft_bad, scale)
        .into_iter()
        .map(|(n, d)| (grade, n, d))
        .collect();
    checks.push(check(
        "glow, blur and shadow",
        "no visible difference",
        bad,
        format!("{soft_n} smooth pixels, {n} over {WRONG}, worst {soft_worst}"),
    ));

    // A border is too thin to be flat, so each painted side is sampled at its
    // middle, letting it sit up to a logical pixel to either side.
    let mut bad = vec![];
    let mut sampled = 0;
    for e in &reference.elements {
        let [x, y, ew, eh] = e.rect;
        let [top, right, bottom, left] = e.border;
        let sides = [
            (top, (x + ew / 2.0, y + top / 2.0), (0, 1), "top"),
            (right, (x + ew - right / 2.0, y + eh / 2.0), (1, 0), "right"),
            (
                bottom,
                (x + ew / 2.0, y + eh - bottom / 2.0),
                (0, 1),
                "bottom",
            ),
            (left, (x + left / 2.0, y + eh / 2.0), (1, 0), "left"),
        ];
        for (width, (px, py), (sx, sy), side) in sides {
            let (px, py) = (
                (px * scale - 0.5).round() as i64,
                (py * scale - 0.5).round() as i64,
            );
            if width * scale < 1.0
                || px < 0
                || py < 0
                || px >= w
                || py >= h
                || masked[(py * w + px) as usize]
            {
                continue;
            }
            sampled += 1;
            let want = r.at(px, py);
            let best = [-2, -1, 0, 1, 2]
                .iter()
                .map(|&o| apart(want, c.at(px + o * sx, py + o * sy)))
                .min()
                .unwrap_or(255);
            let grade = Grade::of(best as f64, SAME as f64, 3.0 * WRONG as f64);
            bad.push((
                grade,
                best as f64,
                format!(
                    "{} {side} at {:.0},{:.0}: {best} levels",
                    e.tag,
                    px as f32 / scale,
                    py as f32 / scale
                ),
            ));
        }
    }
    checks.push(check(
        "border colours",
        "the same colour",
        bad,
        format!("{sampled} sides sampled"),
    ));

    let mut bad = vec![];
    let mut corners = 0;
    for e in &reference.elements {
        if e.radius < 3.0 || !(e.bg || e.border.iter().any(|b| *b > 0.0)) {
            continue;
        }
        let [x, y, ew, eh] = e.rect;
        let radius = e.radius.min(ew / 2.0).min(eh / 2.0);
        for (cx, cy) in [
            (x, y),
            (x + ew - radius, y),
            (x, y + eh - radius),
            (x + ew - radius, y + eh - radius),
        ] {
            let a = area([cx, cy, radius, radius], 0.0);
            let total = ((a.x1 - a.x0).max(0) * (a.y1 - a.y0).max(0)) as usize;
            if total == 0 {
                continue;
            }
            corners += 1;
            let off = (a.y0..a.y1)
                .flat_map(|py| (a.x0..a.x1).map(move |px| (px, py)))
                .filter(|&(px, py)| {
                    !masked[(py * w + px) as usize] && !text[(py * w + px) as usize]
                })
                .filter(|&(px, py)| nearest(r.at(px, py), c, px, py) > 12)
                .count();
            if off > 2 + total / 50 {
                bad.push((
                    Grade::Look,
                    off as f64,
                    format!(
                        "{} radius {} at {cx:.0},{cy:.0}: {off} of {total} px",
                        e.tag, e.radius
                    ),
                ));
            }
        }
    }
    checks.push(check(
        "corner radii",
        "no visible difference",
        bad,
        format!("{corners} corners"),
    ));
}

/// Total departure from the box's commonest colour, and the colour furthest
/// from it.
fn ink(p: &Picture, a: Area) -> (f64, [u8; 3], [u8; 3]) {
    let mut counts: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for y in a.y0..a.y1 {
        for x in a.x0..a.x1 {
            *counts.entry(p.at(x, y)).or_default() += 1;
        }
    }
    let ground = counts
        .iter()
        .max_by_key(|c| *c.1)
        .map(|c| *c.0)
        .unwrap_or_default();
    let luma = |c: [u8; 3]| 0.299 * c[0] as f64 + 0.587 * c[1] as f64 + 0.114 * c[2] as f64;
    let mut by: Vec<([u8; 3], f64, usize)> = counts
        .into_iter()
        .map(|(c, n)| (c, (luma(c) - luma(ground)).abs(), n))
        .collect();
    let total = by.iter().map(|c| c.1 * c.2 as f64).sum();
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    // The mean of the most contrasting twentieth of the inked pixels.
    let inked: usize = by.iter().filter(|c| c.1 > 16.0).map(|c| c.2).sum();
    let take = (inked / 20).max(4);
    let (mut sum, mut n) = ([0usize; 3], 0);
    for (colour, _, count) in by {
        let count = count.min(take - n);
        for i in 0..3 {
            sum[i] += colour[i] as usize * count;
        }
        n += count;
        if n >= take {
            break;
        }
    }
    let n = n.max(1);
    (
        total,
        [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8],
        ground,
    )
}

// Boxes of highlighted code. Token colours there are an accepted difference.
fn code_areas(reference: &Dump) -> Vec<[f32; 4]> {
    const CODE: [&str; 6] = [
        "pre",
        "div.md-code",
        "div.artifact-source",
        "div.filecode",
        "div.diff",
        "div.changes-diff",
    ];
    reference
        .elements
        .iter()
        .filter(|e| CODE.iter().any(|tag| e.tag.starts_with(tag)))
        .map(|e| e.rect)
        .collect()
}

fn within(areas: &[[f32; 4]], x: f32, y: f32) -> bool {
    areas
        .iter()
        .any(|&[ax, ay, w, h]| x >= ax && x < ax + w && y >= ay && y < ay + h)
}

// The share of a box that text paints. A block's pale border and fill stay
// under the threshold.
fn coverage(p: &Picture, a: Area) -> f64 {
    let ground = ink(p, a).2;
    let n = ((a.x1 - a.x0) * (a.y1 - a.y0)).max(1);
    let painted = (a.y0..a.y1)
        .flat_map(|y| (a.x0..a.x1).map(move |x| (x, y)))
        .filter(|&(x, y)| apart(p.at(x, y), ground) > 48)
        .count();
    painted as f64 / n as f64
}

fn weight(reference: &Dump, candidate: &Dump, r: &Picture, c: &Picture, checks: &mut Vec<Check>) {
    let limit = "within 10%";
    if !candidate.has_lines {
        checks.push(not_made(
            "text weight",
            limit,
            "Not measured: the capture has no painted text",
        ));
        return;
    }
    let (ours, theirs) = (join(&reference.lines), join(&candidate.lines));
    let (mut matched, _, _) = pair(&ours, &theirs);
    let code = code_areas(reference);
    matched.retain(|(a, _)| !within(&code, a.x + 1.0, a.base - 4.0));
    let area = |l: &Line, size: f32| {
        Area::new(
            [l.x, l.base - size, l.w, size * 1.3],
            0.5,
            reference.scale,
            r.w,
            r.h,
        )
    };
    // Reference ink, GPUI ink, lines and the worst colour gap, by text style.
    let mut styles: BTreeMap<&str, (f64, f64, usize, Vec<u8>)> = BTreeMap::new();
    for (a, b) in &matched {
        let (ink_a, colour_a, _) = ink(r, area(a, a.size));
        let (ink_b, colour_b, _) = ink(c, area(b, a.size));
        let s = styles.entry(a.style.as_str()).or_default();
        s.0 += ink_a;
        s.1 += ink_b;
        s.2 += 1;
        s.3.push(apart(colour_a, colour_b));
    }
    let (a, b) = styles
        .values()
        .fold((0.0, 0.0), |t, s| (t.0 + s.0, t.1 + s.1));
    if a == 0.0 {
        checks.push(check("text weight", limit, vec![], "no text".into()));
        return;
    }
    let graded = |off: f64| Grade::of(off.abs(), WEIGHT, 2.0 * WEIGHT);
    let total = b / a - 1.0;
    let mut bad = vec![(
        graded(total),
        total.abs() + 1.0,
        format!("All text: {:+.1}%", total * 100.0),
    )];
    let mut colour_bad = vec![];
    for (style, (a, b, n, gaps)) in &mut styles {
        // A few glyphs are too little ink to judge a weight by.
        if *a > 40_000.0 {
            let off = *b / *a - 1.0;
            bad.push((
                graded(off),
                off.abs(),
                format!("{style}: {:+.1}% over {n} lines", off * 100.0),
            ));
        }
        gaps.sort_unstable();
        let median = gaps[gaps.len() / 2];
        colour_bad.push((
            Grade::of(median as f64, 10.0, 32.0),
            median as f64,
            format!("{style}: {median} levels over {n} lines"),
        ));
    }
    checks.push(check(
        "text weight",
        limit,
        bad,
        format!("all text {:+.1}%, {} lines", total * 100.0, matched.len()),
    ));
    checks.push(check(
        "text colour",
        "the same colour",
        colour_bad,
        format!("{} styles", styles.len()),
    ));
}

fn tiles(reference: &Dump, r: &Picture, c: &Picture, masked: &[bool], checks: &mut Vec<Check>) {
    let scale = reference.scale;
    const SIDE: i64 = 16;
    let code = code_areas(reference);
    let mut found = vec![];
    for ty in (0..r.h).step_by(SIDE as usize) {
        for tx in (0..r.w).step_by(SIDE as usize) {
            let centre = |t: i64| (t + SIDE / 2) as f32 / scale;
            if within(&code, centre(tx), centre(ty)) {
                if masked[(ty * r.w + tx) as usize] {
                    continue;
                }
                // Only that a token is painted: its colour is not compared.
                let tile = |grow: i64| Area {
                    x0: (tx - grow).max(0),
                    y0: (ty - grow).max(0),
                    x1: (tx + SIDE + grow).min(r.w),
                    y1: (ty + SIDE + grow).min(r.h),
                };
                let gone = |had: &Picture, has: &Picture| {
                    let most = coverage(had, tile(0));
                    most > 0.08 && coverage(has, tile(3)) < most / 5.0
                };
                if gone(r, c) || gone(c, r) {
                    found.push((
                        TILE_FAIL + 1.0,
                        format!(
                            "tile at {:.0},{:.0}: code painted on one side only",
                            tx as f32 / scale,
                            ty as f32 / scale
                        ),
                    ));
                }
                continue;
            }
            let (mut sum, mut n) = ([0i64; 3], 0i64);
            for y in ty..(ty + SIDE).min(r.h) {
                for x in tx..(tx + SIDE).min(r.w) {
                    if masked[(y * r.w + x) as usize] {
                        continue;
                    }
                    let (a, b) = (r.at(x, y), c.at(x, y));
                    for i in 0..3 {
                        sum[i] += a[i] as i64 - b[i] as i64;
                    }
                    n += 1;
                }
            }
            let mean = sum
                .iter()
                .map(|s| (*s as f64 / n.max(1) as f64).abs())
                .fold(0.0, f64::max);
            if mean > TILE {
                found.push((
                    mean,
                    format!(
                        "tile at {:.0},{:.0}: mean off by {mean:.0}",
                        tx as f32 / scale,
                        ty as f32 / scale
                    ),
                ));
            }
        }
    }
    // One strong tile can be a glyph a pixel over; several are a thing.
    let grade = if found.iter().filter(|f| f.0 > TILE_FAIL).count() >= 3 {
        Grade::Fail
    } else {
        Grade::Look
    };
    let mut bad: Faults = found.into_iter().map(|(m, d)| (grade, m, d)).collect();
    // A small control that was painted and is now blank is too little paint for
    // a tile to notice.
    for mark in reference
        .marks
        .iter()
        .filter(|m| m.rect[2] <= SMALL && m.rect[3] <= SMALL)
    {
        let area = Area::new(mark.rect, 0.0, scale, r.w, r.h);
        let empty = area.x1 <= area.x0 || area.y1 <= area.y0;
        if empty || masked[(area.y0 * r.w + area.x0) as usize] {
            continue;
        }
        let (had, has) = (ink(r, area).0, ink(c, area).0);
        if had > INK && has < had / 4.0 {
            bad.push((
                Grade::Fail,
                f64::MAX,
                format!("{}: Painted in the reference, blank here", mark.name),
            ));
        }
    }
    checks.push(check(
        "missing or moved paint",
        "nothing missing",
        bad,
        format!("{SIDE} px tiles"),
    ));
}

/// The reference greyed, red where more than 2 levels apart and magenta over 32.
pub fn difference(reference: &RgbImage, candidate: &RgbImage) -> RgbImage {
    RgbImage::from_fn(reference.width(), reference.height(), |x, y| {
        let a = reference.get_pixel(x, y).0;
        let b = if x < candidate.width() && y < candidate.height() {
            candidate.get_pixel(x, y).0
        } else {
            [0, 0, 0]
        };
        match apart(a, b) {
            0..=2 => {
                let g = (a[0] as u32 + a[1] as u32 + a[2] as u32) / 3;
                let g = if g > 128 { 190 + g / 4 } else { 30 + g / 4 } as u8;
                Rgb([g, g, g])
            }
            3..=32 => Rgb([255, 60, 40]),
            _ => Rgb([230, 0, 220]),
        }
    })
}

/// Compares one fixture. `masks` are mark names or `x,y,w,h` rectangles left
/// out of the pixel checks, and are listed in the outcome.
pub fn compare(
    name: &str,
    reference: (&Dump, &RgbImage),
    candidate: (&Dump, &RgbImage),
    masks: &[String],
) -> Outcome {
    let (rd, ri) = reference;
    let (cd, ci) = candidate;
    let mut checks = vec![];
    geometry(rd, cd, &mut checks);
    let mut over2 = 100.0;
    if ri.dimensions() != ci.dimensions() {
        let why = format!(
            "Sizes differ: {:?} and {:?}",
            ri.dimensions(),
            ci.dimensions()
        );
        checks.push(not_made("pixels", "same size", &why));
    } else {
        let (w, h) = (ri.width() as i64, ri.height() as i64);
        let (r, c) = (Picture { image: ri, w, h }, Picture { image: ci, w, h });
        let areas = masks.iter().flat_map(|m| {
            let named = rd
                .marks
                .iter()
                .filter(move |k| &k.name == m)
                .map(|k| k.rect);
            let numbers: Vec<f32> = m.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            named
                .chain(<[f32; 4]>::try_from(numbers).ok())
                .map(|rect| Area::new(rect, 0.0, rd.scale, w, h))
        });
        let masked = mask(w, h, areas);
        colours(rd, &r, &c, &masked, &mut checks);
        weight(rd, cd, &r, &c, &mut checks);
        tiles(rd, &r, &c, &masked, &mut checks);
        let n = ri
            .pixels()
            .zip(ci.pixels())
            .filter(|(a, b)| apart(a.0, b.0) > 2)
            .count();
        over2 = 100.0 * n as f64 / (w * h) as f64;
    }
    Outcome {
        fixture: name.into(),
        grade: checks.iter().map(|c| c.grade).max().unwrap_or_default(),
        checks,
        masks: masks.to_vec(),
        over2,
    }
}

/// Drops everything outside the named parts of the reference from both
/// layouts, and returns masks that cover the rest of the picture.
fn only(parts: &[&str], reference: &mut Dump, candidate: &mut Dump) -> Result<Vec<String>> {
    let mut kept: Vec<[f32; 4]> = vec![];
    for part in parts {
        let numbers: Vec<f32> = part
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if let Ok(rect) = <[f32; 4]>::try_from(numbers) {
            kept.push(rect);
            continue;
        }
        let wanted = [part.to_string()];
        let before = kept.len();
        kept.extend(
            reference
                .marks
                .iter()
                .filter(|m| crate::named(&wanted, &m.name))
                .map(|m| m.rect),
        );
        if kept.len() == before {
            bail!("The reference has no element named {part}");
        }
    }
    drop_covered(reference, candidate);
    let (width, height) = (reference.width, reference.height);
    // The candidate is given room, so that a moved edge is reported and not lost.
    for (dump, slack) in [(reference, 1.0), (candidate, MOVED)] {
        let inside = |[x, y, w, h]: [f32; 4], px: f32, py: f32| {
            px >= x - slack && py >= y - slack && px <= x + w + slack && py <= y + h + slack
        };
        let held = |r: [f32; 4]| {
            kept.iter()
                .any(|&k| inside(k, r[0], r[1]) && inside(k, r[0] + r[2], r[1] + r[3]))
        };
        dump.marks.retain(|m| held(m.rect));
        dump.elements.retain(|e| held(e.rect));
        dump.lines
            .retain(|l| kept.iter().any(|&k| inside(k, l.x, l.base)));
    }

    // The rest, as one rectangle for each gap in each horizontal band.
    let mut edges: Vec<f32> = kept
        .iter()
        .flat_map(|k| [k[1], k[1] + k[3]])
        .chain([0.0, height])
        .map(|y| y.clamp(0.0, height))
        .collect();
    edges.sort_by(f32::total_cmp);
    edges.dedup();
    let mut masks = vec![format!("Compared only: {}", parts.join(" "))];
    for band in edges.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        let mut spans: Vec<(f32, f32)> = kept
            .iter()
            .filter(|k| k[1] <= top && k[1] + k[3] >= bottom)
            .map(|k| (k[0], k[0] + k[2]))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut x = 0.0f32;
        for (start, end) in spans.into_iter().chain([(width, width)]) {
            if start > x {
                masks.push(format!("{x},{top},{},{}", start - x, bottom - top));
            }
            x = x.max(end);
        }
    }
    Ok(masks)
}

/// A screen drawn without the app behind its dialog has no match for what the
/// reference covers, and one drawn over the app must not be charged for it.
fn drop_covered(reference: &mut Dump, candidate: &mut Dump) {
    let near = |a: f32, b: f32| (a - b).abs() <= MOVED;
    for l in reference.lines.iter().filter(|l| l.behind) {
        candidate
            .lines
            .retain(|c| !(c.text == l.text && near(c.x, l.x) && near(c.base, l.base)));
    }
    for m in reference.marks.iter().filter(|m| m.behind) {
        let mut free: Vec<&Mark> = candidate.marks.iter().collect();
        if let Some(hidden) = take_nearest(&mut free, m).map(|c| c.rect) {
            let at = candidate
                .marks
                .iter()
                .position(|c| c.name == m.name && c.rect == hidden);
            at.map(|at| candidate.marks.remove(at));
        }
    }
    reference.marks.retain(|m| !m.behind);
    reference.elements.retain(|e| !e.behind);
    reference.lines.retain(|l| !l.behind);
}

/// Takes the mark of the same name that lies closest, so that each of several
/// elements sharing a name is compared with its own.
fn take_nearest<'a>(free: &mut Vec<&'a Mark>, mark: &Mark) -> Option<&'a Mark> {
    let off = |m: &&Mark| (m.rect[0] - mark.rect[0]).abs() + (m.rect[1] - mark.rect[1]).abs();
    let (at, _) = free
        .iter()
        .enumerate()
        .filter(|(_, m)| m.name == mark.name)
        .min_by(|a, b| off(a.1).total_cmp(&off(b.1)))?;
    Some(free.remove(at))
}

// Compares one fixture on disk and puts its pictures into the report.
/// A fixture that cannot be compared fails alone, with why.
fn unreadable(name: &str, error: &anyhow::Error) -> Outcome {
    let why = format!("{error:#}");
    Outcome {
        fixture: name.into(),
        grade: Grade::Fail,
        checks: vec![check(
            "Comparable",
            "both captures read and hold the compared parts",
            vec![(Grade::Fail, 1.0, why.clone())],
            why,
        )],
        masks: vec![],
        over2: 0.0,
    }
}

fn one(name: &str, reference: &Path, candidate: &Path, target: &Path) -> Result<(Outcome, u32)> {
    let read = |dir: &Path| -> Result<_> {
        let png = dir.join(format!("{name}.png"));
        let image = image::open(&png)
            .with_context(|| format!("read {}", png.display()))?
            .to_rgb8();
        Ok((Dump::read(&dir.join(format!("{name}.json")))?, image))
    };
    let (rd, ri) = read(reference)?;
    let (cd, ci) = read(candidate)?;
    let masks: Vec<String> = std::fs::read_to_string(candidate.join(format!("{name}.masks")))
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default();
    let (mut rd, mut cd, mut masks) = (rd, cd, masks);
    if let Ok(parts) = std::fs::read_to_string(candidate.join(format!("{name}.only"))) {
        let parts: Vec<&str> = parts
            .lines()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if !parts.is_empty() {
            masks
                .extend(only(&parts, &mut rd, &mut cd).with_context(|| format!("compare {name}"))?);
        }
    }
    drop_half_hidden(&mut rd, &mut cd);
    let outcome = compare(name, (&rd, &ri), (&cd, &ci), &masks);
    for (folder, dir) in [("ref", reference), ("gpui", candidate)] {
        std::fs::copy(
            dir.join(format!("{name}.png")),
            target.join(folder).join(format!("{name}.png")),
        )?;
    }
    difference(&ri, &ci).save(target.join("diff").join(format!("{name}.png")))?;
    Ok((outcome, rd.width as u32))
}

// A line cut by the edge of a footer or header counts on neither side unless
// its baseline shows: the two captures disagree on what a sliver is. The edges
// are the reference's, which the boxes comparison holds GPUI to.
fn drop_half_hidden(reference: &mut Dump, candidate: &mut Dump) {
    let bars: Vec<(bool, [f32; 4])> = reference
        .elements
        .iter()
        .filter_map(|e| {
            let top = e.tag.starts_with("footer");
            (top || e.tag.starts_with("header")).then_some((top, e.rect))
        })
        .collect();
    let hidden = |line: &Line| {
        // GPUI captures give no size.
        let size = if line.size > 0.0 { line.size } else { 13.0 };
        bars.iter().any(|&(footer, [x, y, w, h])| {
            if line.x < x || line.x >= x + w {
                return false;
            }
            if footer {
                line.base > y && line.base - size * 0.8 < y
            } else {
                let edge = y + h;
                line.base <= edge && line.base > edge - size * 0.5
            }
        })
    };
    reference.lines.retain(|l| !hidden(l));
    candidate.lines.retain(|l| !hidden(l));
}

/// Compares every fixture the candidate folder holds, or those named, writes
/// the report and prints a line for each. True when none fails.
pub fn folders(
    reference: &Path,
    candidate: &Path,
    target: &Path,
    wanted: &[String],
) -> Result<bool> {
    let mut names: Vec<String> = std::fs::read_dir(candidate)
        .with_context(|| format!("read {}: Capture the GPUI side first", candidate.display()))?
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .to_str()?
                .strip_suffix(".png")
                .map(String::from)
        })
        .filter(|n| crate::named(wanted, n))
        .collect();
    names.sort();
    if names.is_empty() {
        bail!("Nothing to compare in {}", candidate.display());
    }
    for folder in ["ref", "gpui", "diff"] {
        std::fs::create_dir_all(target.join(folder))?;
    }
    // A few threads: a whole set takes minutes on one.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let done: Vec<(Outcome, u32)> = std::thread::scope(|scope| {
        let workers: Vec<_> = names
            .chunks(names.len().div_ceil(threads))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|name| {
                            one(name, reference, candidate, target)
                                .unwrap_or_else(|e| (unreadable(name, &e), 0))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| {
                w.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let mut rows = done;
    for (outcome, _) in &rows {
        let said: Vec<String> = outcome
            .checks
            .iter()
            .filter(|c| c.grade != Grade::Pass)
            .map(|c| format!("{} {} ({})", c.grade.word(), c.name, c.measured))
            .collect();
        println!(
            "{} {}{}{}",
            outcome.grade.word(),
            outcome.fixture,
            if said.is_empty() { "" } else { ": " },
            said.join(", ")
        );
    }
    // Fails come first, then what a person should look at.
    rows.sort_by(|a, b| {
        b.0.grade
            .cmp(&a.0.grade)
            .then(a.0.fixture.cmp(&b.0.fixture))
    });
    let (outcomes, widths): (Vec<Outcome>, Vec<u32>) = rows.into_iter().unzip();
    crate::report::write(target, &outcomes, &widths)?;
    let count = |g: Grade| outcomes.iter().filter(|o| o.grade == g).count();
    println!(
        "{} pass, {} to look at, {} fail. Report: {}",
        count(Grade::Pass),
        count(Grade::Look),
        count(Grade::Fail),
        target.join("index.html").display()
    );
    Ok(count(Grade::Fail) == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dump::Mark;

    /// Two lines of striped "glyphs" on white, `stroke` device pixels wide each.
    fn scene(dy: f32, pitch: f32, stroke: u32, paper: u8, second: &str) -> (Dump, RgbImage) {
        let mut image = RgbImage::from_pixel(400, 200, Rgb([paper; 3]));
        let mut lines = vec![];
        for (i, text) in ["The first line", second].into_iter().enumerate() {
            let base = 30.0 + dy + pitch * i as f32;
            for glyph in 0..20u32 {
                for x in 0..stroke {
                    for y in (((base - 10.0) * 2.0) as u32)..((base * 2.0) as u32) {
                        image.put_pixel(40 + glyph * 12 + x, y, Rgb([20; 3]));
                    }
                }
            }
            lines.push(Line {
                text: text.into(),
                x: 20.0,
                w: 120.0,
                base,
                size: 14.0,
                style: "body".into(),
                ..Line::default()
            });
        }
        let dump = Dump {
            width: 200.0,
            height: 100.0,
            scale: 2.0,
            marks: vec![Mark {
                name: "panel".into(),
                rect: [10.0, 10.0 + dy, 180.0, 60.0],
                ..Mark::default()
            }],
            lines,
            has_lines: true,
            ..Dump::default()
        };
        (dump, image)
    }

    /// The checks that did not pass, with their grades.
    fn graded(candidate: (Dump, RgbImage)) -> Vec<(&'static str, Grade)> {
        let reference = scene(0.0, 24.0, 5, 255, "The second line");
        let outcome = compare(
            "t",
            (&reference.0, &reference.1),
            (&candidate.0, &candidate.1),
            &[],
        );
        outcome
            .checks
            .into_iter()
            .filter(|c| c.grade != Grade::Pass)
            .map(|c| (c.name, c.grade))
            .collect()
    }

    fn has(found: &[(&str, Grade)], name: &str, grade: Grade) -> bool {
        found.iter().any(|f| f.0 == name && f.1 == grade)
    }

    #[test]
    fn the_reference_and_a_one_pixel_shift_pass() {
        assert_eq!(graded(scene(0.0, 24.0, 5, 255, "The second line")), []);
        let shifted = graded(scene(1.0, 24.0, 5, 255, "The second line"));
        assert!(shifted.iter().all(|f| f.1 != Grade::Fail), "{shifted:?}");
        assert!(!has(&shifted, "box edges", Grade::Look), "{shifted:?}");
    }

    #[test]
    fn a_shift_is_looked_at_and_a_move_fails() {
        assert!(has(
            &graded(scene(2.0, 24.0, 5, 255, "The second line")),
            "box edges",
            Grade::Look
        ));
        let moved = graded(scene(6.0, 24.0, 5, 255, "The second line"));
        assert!(
            has(&moved, "box edges", Grade::Fail) && has(&moved, "baselines", Grade::Fail),
            "{moved:?}"
        );
    }

    #[test]
    fn a_line_height_off_is_reported() {
        assert!(has(
            &graded(scene(0.0, 26.0, 5, 255, "The second line")),
            "height down the page",
            Grade::Look
        ));
    }

    #[test]
    fn a_wrong_colour_fails_and_one_level_passes() {
        assert_eq!(graded(scene(0.0, 24.0, 5, 254, "The second line")), []);
        assert!(has(
            &graded(scene(0.0, 24.0, 5, 230, "The second line")),
            "flat colours",
            Grade::Fail
        ));
    }

    #[test]
    fn heavier_text_is_looked_at_then_fails() {
        // Six device pixels for five is 20% more ink, seven is 40%.
        assert!(has(
            &graded(scene(0.0, 24.0, 7, 255, "The second line")),
            "text weight",
            Grade::Fail
        ));
    }

    #[test]
    fn wrong_text_fails() {
        assert!(has(
            &graded(scene(0.0, 24.0, 5, 255, "The second")),
            "line breaks",
            Grade::Fail
        ));
    }

    #[test]
    fn a_missing_element_fails() {
        let mut candidate = scene(0.0, 24.0, 5, 255, "The second line");
        candidate.0.marks.clear();
        assert!(has(&graded(candidate), "box edges", Grade::Fail));
    }

    #[test]
    fn a_part_of_the_window_is_compared_alone() {
        let (mut reference, image) = scene(0.0, 24.0, 5, 255, "The second line");
        reference.marks.push(Mark {
            name: "behind".into(),
            rect: [0.0, 80.0, 20.0, 10.0],
            ..Mark::default()
        });
        let (mut candidate, other) = scene(0.0, 24.0, 5, 255, "The second line");
        let masks = only(&["pan*"], &mut reference, &mut candidate).unwrap();
        let outcome = compare("t", (&reference, &image), (&candidate, &other), &masks);
        assert!(
            outcome
                .checks
                .iter()
                .all(|c| c.name != "box edges" || c.grade == Grade::Pass)
        );
    }
}
