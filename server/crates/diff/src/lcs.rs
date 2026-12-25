//! The longest common subsequence of two lists, by Myers' two-sided search
//! with a bound on its depth. The search order decides which of several equal
//! answers is given, and has to stay as it is for hunks to stay the same.

/// A run of equal elements: a[x + i] == b[y + i] for i below len.
#[derive(Debug, Clone, Copy)]
struct Diag {
    x: i64,
    y: i64,
    len: i64,
}

/// A stretch of a replaced by a stretch of b.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub start: usize,
    pub end: usize,
    pub new_start: usize,
    pub new_end: usize,
}

/// How deep each side searches before the best partial answers are joined.
const LIMIT: i64 = 50;
const FAR: i64 = 1 << 25;

/// For each depth d, the x reached on diagonal k at index (d + k) / 2.
#[derive(Default)]
struct Labels(Vec<Vec<i64>>);

impl Labels {
    fn set(&mut self, d: i64, k: i64, x: i64) {
        while self.0.len() <= d as usize {
            self.0.push(vec![0; self.0.len() + 1]);
        }
        self.0[d as usize][((d + k) / 2) as usize] = x;
    }
    fn get(&self, d: i64, k: i64) -> i64 {
        self.0[d as usize][((d + k) / 2) as usize]
    }
}

struct Graph<'a, T> {
    a: &'a [T],
    b: &'a [T],
    forward: Labels,
    backward: Labels,
    ux: i64,
    uy: i64,
    delta: i64,
}

pub fn changes<T: PartialEq>(a: &[T], b: &[T]) -> Vec<Change> {
    let (ux, uy) = (a.len() as i64, b.len() as i64);
    let mut g = Graph {
        a,
        b,
        forward: Labels::default(),
        backward: Labels::default(),
        ux,
        uy,
        delta: ux - uy,
    };
    let mut out = Vec::new();
    let (mut x, mut y) = (0, 0);
    let end = Diag {
        x: ux,
        y: uy,
        len: 0,
    };
    for d in g.two_sided().into_iter().chain([end]) {
        if x < d.x || y < d.y {
            out.push(Change {
                start: x as usize,
                end: d.x as usize,
                new_start: y as usize,
                new_end: d.y as usize,
            });
        }
        (x, y) = (d.x + d.len, d.y + d.len);
    }
    out
}

/// Whether depth d has a diagonal k.
fn valid(d: i64, k: i64) -> bool {
    d >= 0 && -d <= k && k <= d
}

fn sorted(mut list: Vec<Diag>) -> Vec<Diag> {
    list.sort_by_key(|d| (d.x, -d.len));
    list
}

impl<T: PartialEq> Graph<'_, T> {
    fn look_forward(&self, k: i64, x: i64) -> i64 {
        let y = x - k;
        if x >= self.ux || y >= self.uy {
            return x;
        }
        let a = &self.a[x as usize..self.ux as usize];
        let b = &self.b[y as usize..self.uy as usize];
        x + a.iter().zip(b).take_while(|(a, b)| a == b).count() as i64
    }

    fn look_backward(&self, k: i64, x: i64) -> i64 {
        let y = x - (k + self.delta);
        if x <= 0 || y <= 0 {
            return x;
        }
        let (a, b) = (
            self.a[..x as usize].iter().rev(),
            self.b[..y as usize].iter().rev(),
        );
        x - a.zip(b).take_while(|(a, b)| a == b).count() as i64
    }

    fn set_forward(&mut self, d: i64, k: i64, x: i64) {
        let x = self.look_forward(k, x);
        self.forward.set(d, k, x);
    }

    fn set_backward(&mut self, d: i64, k: i64, x: i64) {
        let x = self.look_backward(k, x);
        self.backward.set(d, k, x);
    }

    /// Extends the forward paths from depth d to d + 1.
    fn step_forward(&mut self, d: i64) {
        self.set_forward(d + 1, -(d + 1), self.forward.get(d, -d));
        self.set_forward(d + 1, d + 1, self.forward.get(d, d) + 1);
        for k in (-d + 1..d).step_by(2) {
            let v = self.look_forward(k, self.forward.get(d, k - 1) + 1);
            let h = self.look_forward(k, self.forward.get(d, k + 1));
            self.set_forward(d + 1, k, v.max(h));
        }
    }

    fn step_backward(&mut self, d: i64) {
        self.set_backward(d + 1, -(d + 1), self.backward.get(d, -d) - 1);
        self.set_backward(d + 1, d + 1, self.backward.get(d, d));
        for k in (-d + 1..d).step_by(2) {
            let v = self.look_backward(k, self.backward.get(d, k - 1));
            let h = self.look_backward(k, self.backward.get(d, k + 1) - 1);
            self.set_backward(d + 1, k, v.min(h));
        }
    }

    /// The path from the start to where depth d reached on diagonal k.
    fn forward_path(&self, mut d: i64, mut k: i64) -> Vec<Diag> {
        let mut out: Vec<Diag> = Vec::new();
        let mut x = self.forward.get(d, k);
        while x != 0 || x - k != 0 {
            if valid(d - 1, k - 1) && x - 1 == self.forward.get(d - 1, k - 1) {
                (d, k, x) = (d - 1, k - 1, x - 1);
                continue;
            }
            if valid(d - 1, k + 1) && x == self.forward.get(d - 1, k + 1) {
                (d, k) = (d - 1, k + 1);
                continue;
            }
            x -= 1;
            let y = x - k;
            match out.last_mut() {
                Some(l) if l.x == x + 1 && l.y == y + 1 => {
                    *l = Diag {
                        x,
                        y,
                        len: l.len + 1,
                    }
                }
                _ => out.push(Diag { x, y, len: 1 }),
            }
        }
        out.reverse();
        out
    }

    /// The path from where depth d reached on diagonal k to the end.
    fn backward_path(&self, mut d: i64, mut k: i64) -> Vec<Diag> {
        let mut out: Vec<Diag> = Vec::new();
        let mut x = self.backward.get(d, k);
        while x != self.ux || x - (k + self.delta) != self.uy {
            if valid(d - 1, k - 1) && x == self.backward.get(d - 1, k - 1) {
                (d, k) = (d - 1, k - 1);
                continue;
            }
            if valid(d - 1, k + 1) && x + 1 == self.backward.get(d - 1, k + 1) {
                (d, k, x) = (d - 1, k + 1, x + 1);
                continue;
            }
            let y = x - (k + self.delta);
            match out.last_mut() {
                Some(l) if l.x + l.len == x && l.y + l.len == y => l.len += 1,
                _ => out.push(Diag { x, y, len: 1 }),
            }
            x += 1;
        }
        out
    }

    fn two_sided(&mut self) -> Vec<Diag> {
        self.set_forward(0, 0, 0);
        self.set_backward(0, 0, self.ux);
        for d in 0..LIMIT {
            if let Some(k) = self.meets(d, d) {
                return self.join(d, d, k);
            }
            self.step_forward(d);
            if let Some(k) = self.meets(d + 1, d) {
                return self.join(d + 1, d, k);
            }
            self.step_backward(d);
        }

        // Too far apart: the path that got furthest from each end is kept, and
        // where the two overlap one gives way.
        let (mut best, mut at) = (-1, None);
        for k in (-LIMIT..=LIMIT).step_by(2) {
            let x = self.forward.get(LIMIT, k);
            let y = x - k;
            if x + y > best && x <= self.ux && y <= self.uy {
                (best, at) = (x + y, Some(k));
            }
        }
        let mut list = at.map_or_else(Vec::new, |k| self.forward_path(LIMIT, k));
        let (mut best, mut at) = (FAR, None);
        for k in (-LIMIT..=LIMIT).step_by(2) {
            let x = self.backward.get(LIMIT, k);
            let y = x - (k + self.delta);
            if x + y < best && x >= 0 && y >= 0 {
                (best, at) = (x + y, Some(k));
            }
        }
        list.extend(at.map_or_else(Vec::new, |k| self.backward_path(LIMIT, k)));
        fix(list)
    }

    /// The diagonal the forward path of depth df and the backward one of depth
    /// db meet on, if they do.
    fn meets(&self, df: i64, db: i64) -> Option<i64> {
        if (df + db + self.delta) % 2 != 0 {
            return None;
        }
        let (min, max) = ((-df).max(-db + self.delta), df.min(db + self.delta));
        for k in (min..=max).step_by(2) {
            if self.backward.get(db, k - self.delta) > self.forward.get(df, k) {
                continue;
            }
            for l in (k..=max).step_by(2) {
                let x = self.forward.get(df, l);
                let u = self.backward.get(db, l - self.delta);
                if x == u || u == 0 || u - l == 0 || x - l == self.uy || x == self.ux {
                    return Some(l);
                }
            }
            return Some(k);
        }
        None
    }

    /// The whole path through the diagonal two paths meet on.
    fn join(&mut self, df: i64, db: i64, kf: i64) -> Vec<Diag> {
        let x = self.forward.get(df, kf);
        let y = x - kf;
        let kb = kf - self.delta;
        let u = self.backward.get(db, kb);
        let v = u - kf;
        let both = |mut a: Vec<Diag>, b: Vec<Diag>| {
            a.extend(b);
            sorted(a)
        };

        if x == u {
            return both(self.forward_path(df, kf), self.backward_path(db, kb));
        }
        // The forward path one step shorter may end beside the backward one.
        let k = u - 1 - v;
        if u > 0 && valid(df - 1, k) && self.forward.get(df - 1, k) == u - 1 {
            return both(self.forward_path(df - 1, k), self.backward_path(db, kb));
        }
        let k = u - (v - 1);
        if v > 0 && valid(df - 1, k) && self.forward.get(df - 1, k) == u {
            return both(self.forward_path(df - 1, k), self.backward_path(db, kb));
        }
        // A path along an edge shares nothing, so the other is the answer.
        if u == 0 || v == 0 {
            return self.backward_path(db, kb);
        }
        if x == self.ux || y == self.uy {
            return self.forward_path(df, kf);
        }
        let k = x + 1 - y - self.delta;
        if x < self.ux && valid(db - 1, k) && self.backward.get(db - 1, k) == x + 1 {
            return both(
                self.backward_path(db - 1, kb + 1),
                self.forward_path(df, kf),
            );
        }
        let k = x - (y + 1) - self.delta;
        if y < self.uy && valid(db - 1, k) && self.backward.get(db - 1, k) == x {
            return both(
                self.backward_path(db - 1, kb - 1),
                self.forward_path(df, kf),
            );
        }

        // Another path is worked out, from the start to where the backward one begins.
        let back = self.backward_path(db, kb);
        let (ux, uy) = (self.ux, self.uy);
        (self.ux, self.uy) = (u, v);
        let front = self.forward_only();
        (self.ux, self.uy) = (ux, uy);
        both(back, front)
    }

    /// The forward path at (d, k) when it has reached the end.
    fn done(&self, d: i64, k: i64) -> Option<Vec<Diag>> {
        let x = self.forward.get(d, k);
        (x == self.ux && x - k == self.uy).then(|| self.forward_path(d, k))
    }

    /// The forward search alone. Each diagonal is checked as it is set, so the
    /// first that arrives is the answer.
    fn forward_only(&mut self) -> Vec<Diag> {
        self.set_forward(0, 0, 0);
        if let Some(path) = self.done(0, 0) {
            return path;
        }
        for d in 0..LIMIT {
            self.set_forward(d + 1, -(d + 1), self.forward.get(d, -d));
            if let Some(path) = self.done(d + 1, -(d + 1)) {
                return path;
            }
            self.set_forward(d + 1, d + 1, self.forward.get(d, d) + 1);
            if let Some(path) = self.done(d + 1, d + 1) {
                return path;
            }
            for k in (-d + 1..d).step_by(2) {
                let v = self.look_forward(k, self.forward.get(d, k - 1) + 1);
                let h = self.look_forward(k, self.forward.get(d, k + 1));
                self.set_forward(d + 1, k, v.max(h));
                if let Some(path) = self.done(d + 1, k) {
                    return path;
                }
            }
        }
        let (mut best, mut at) = (-1, None);
        for k in (-LIMIT..=LIMIT).step_by(2) {
            let x = self.forward.get(LIMIT, k);
            let y = x - k;
            if x + y > best && x <= self.ux && y <= self.uy {
                (best, at) = (x + y, Some(k));
            }
        }
        at.map_or_else(Vec::new, |k| self.forward_path(LIMIT, k))
    }
}

/// Keeps the longest runs that can all be part of one answer.
fn fix(mut list: Vec<Diag>) -> Vec<Diag> {
    crate::gosort::by(&mut list, |a, b| a.len > b.len);
    let mut kept: Vec<Diag> = Vec::with_capacity(list.len());
    for next in list {
        if let Some(d) = kept.iter().try_fold(next, |d, k| fit(*k, d)) {
            kept.push(d);
        }
    }
    sorted(kept)
}

/// The part of next that can follow or precede a run already kept.
fn fit(kept: Diag, mut next: Diag) -> Option<Diag> {
    if next.x <= kept.x && kept.x < next.x + next.len {
        next.len = kept.x - next.x;
    }
    if next.len > 0 && kept.x <= next.x && next.x < kept.x + kept.len {
        let by = kept.x + kept.len - next.x;
        next = Diag {
            x: next.x + by,
            y: next.y + by,
            len: next.len - by,
        };
    }
    if next.len > 0 && next.y <= kept.y && kept.y < next.y + next.len {
        next.len = kept.y - next.y;
    }
    if next.len > 0 && kept.y <= next.y && next.y < kept.y + kept.len {
        let by = kept.y + kept.len - next.y;
        next = Diag {
            x: next.x + by,
            y: next.y + by,
            len: next.len - by,
        };
    }
    let before = next.x + next.len <= kept.x && next.y + next.len <= kept.y;
    let after = kept.x + kept.len <= next.x && kept.y + kept.len <= next.y;
    (next.len > 0 && (before || after)).then_some(next)
}
