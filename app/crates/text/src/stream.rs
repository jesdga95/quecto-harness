//! Smooth streaming. Text arrives in bursts, so it is revealed at a steady
//! pace, a whole word at a time and a moment behind the source, and each word
//! fades in as it appears. Time is passed in, so all of it can be tested.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How far behind the source the reveal may fall before it speeds up, in
/// seconds, and the slowest it goes, in characters a second.
const CATCH_UP: f32 = 0.3;
const MIN_RATE: f32 = 90.0;
pub const FADE: Duration = Duration::from_millis(420);
/// How long the source must be still before a word at its end counts as whole.
const HOLD: Duration = Duration::from_millis(350);
/// The longest the drawn text waits behind the reveal.
const PAINT: Duration = Duration::from_millis(66);

/// How much of a growing source is on screen.
#[derive(Debug)]
pub struct Reveal {
    pos: usize,
    /// Characters the pace has allowed past `pos`, short of a whole word.
    credit: f32,
    shown: usize,
    last: Instant,
    painted: Instant,
    changed: Instant,
    live: bool,
    was_live: bool,
}

impl Reveal {
    /// What is already there when a view opens is shown at once.
    pub fn new(source: &str, live: bool, now: Instant) -> Reveal {
        Reveal {
            pos: source.len(),
            credit: 0.0,
            shown: source.len(),
            last: now,
            painted: now,
            changed: now,
            live,
            was_live: live,
        }
    }

    /// Takes a new state of the source. `still` turns pacing off.
    pub fn set(&mut self, old: &str, new: &str, live: bool, still: bool, now: Instant) {
        if self.pos >= old.len() {
            self.last = now;
            self.credit = 0.0;
        }
        if new != old {
            self.changed = now;
        }
        self.live = live;
        self.was_live |= live;
        let grew = new.starts_with(&old[..old.floor_char_boundary(self.pos)]);
        if still || !self.was_live || !grew || self.pos > new.len() {
            self.pos = new.len();
            self.shown = new.len();
            self.was_live = live;
        }
    }

    /// True while the text shown is that of a stream.
    pub fn streaming(&self) -> bool {
        self.was_live
    }

    /// Moves the reveal on to `now`. True when the drawn text changed.
    pub fn tick(&mut self, source: &str, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last)
            .min(Duration::from_millis(64));
        self.last = now;
        let moved = self.pos < source.len() && self.advance(source, dt.as_secs_f32(), now);
        let caught = self.pos >= source.len();
        if caught && !self.live {
            self.was_live = false;
        }
        let due = caught || !moved || now.saturating_duration_since(self.painted) >= PAINT;
        if due && self.shown != self.pos {
            self.shown = self.pos;
            self.painted = now;
            return true;
        }
        false
    }

    fn advance(&mut self, source: &str, dt: f32, now: Instant) -> bool {
        let from = source.floor_char_boundary(self.pos);
        let left = source[from..].chars().count() as f32;
        let rate = MIN_RATE.max(left / CATCH_UP);
        self.credit = (self.credit + rate * dt).min(left);
        // Whole words only, each with the white space before it.
        let (mut next, mut spent, mut seen, mut in_word) = (from, 0, 0, false);
        for (i, c) in source[from..].char_indices() {
            if c.is_whitespace() && in_word {
                if seen as f32 > self.credit {
                    break;
                }
                (next, spent) = (from + i, seen);
            }
            in_word = !c.is_whitespace();
            seen += 1;
        }
        if seen as f32 <= self.credit {
            (next, spent) = (source.len(), seen);
        }
        if next == from {
            return true;
        }
        let quiet = now.saturating_duration_since(self.changed) >= HOLD;
        if next == source.len() && self.live && !quiet && !source.ends_with(char::is_whitespace) {
            // A word still arriving waits for the rest of it.
            match source[..next].rfind([' ', '\n']) {
                Some(gap) if gap + 1 > from => {
                    next = gap + 1;
                    spent = source[from..next].chars().count();
                }
                _ => return false,
            }
        }
        self.credit = (self.credit - spent as f32).max(0.0);
        self.pos = next;
        true
    }

    pub fn shown(&self) -> usize {
        self.shown
    }

    /// True while the source streams or the reveal is behind it.
    pub fn busy(&self, source: &str) -> bool {
        self.live || self.shown < source.len()
    }

    /// Whether another frame would move the reveal, and if only the hold can,
    /// how long until it lapses.
    pub fn next(&self, source: &str, now: Instant) -> Option<Duration> {
        if self.pos >= source.len() {
            return (self.shown != self.pos).then_some(Duration::ZERO);
        }
        let held = self.live
            && !source.ends_with(char::is_whitespace)
            && !source[source.floor_char_boundary(self.pos)..].contains([' ', '\n']);
        let still = now.saturating_duration_since(self.changed);
        Some(if held {
            HOLD.saturating_sub(still)
        } else {
            Duration::ZERO
        })
    }
}

/// Text drawn at one moment.
#[derive(Clone, Debug)]
struct Stamp {
    from: usize,
    to: usize,
    at: Instant,
}

/// When each stretch of the drawn text appeared, for the words still fading.
#[derive(Clone, Default, Debug)]
pub struct Fade {
    stamps: VecDeque<Stamp>,
    settled: usize,
}

impl Fade {
    /// Starts with `len` bytes of old text, which does not fade.
    pub fn settled(len: usize) -> Fade {
        Fade {
            stamps: VecDeque::new(),
            settled: len,
        }
    }

    /// Records that the drawn text reached `len` bytes at `now`.
    pub fn record(&mut self, len: usize, now: Instant) {
        let top = self.stamps.back().map_or(self.settled, |s| s.to);
        if len > top {
            self.stamps.push_back(Stamp {
                from: top,
                to: len,
                at: now,
            });
        }
        while self
            .stamps
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) >= FADE + PAINT)
        {
            if let Some(stamp) = self.stamps.pop_front() {
                self.settled = stamp.to;
            }
        }
    }

    /// The opacity of a word starting at byte `at`. Words drawn together start
    /// one after another over the time until the next are drawn.
    pub fn alpha(&self, at: usize, now: Instant) -> f32 {
        if at < self.settled {
            return 1.0;
        }
        let Some(stamp) = self.stamps.iter().find(|s| s.to > at) else {
            return 1.0;
        };
        let place = at.saturating_sub(stamp.from) as f32 / (stamp.to - stamp.from) as f32;
        let begins = stamp.at + PAINT.mul_f32(place);
        ease(now.saturating_duration_since(begins).as_secs_f32() / FADE.as_secs_f32())
    }

    pub fn active(&self) -> bool {
        !self.stamps.is_empty()
    }
}

/// The CSS `ease` curve.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let curve = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let mid = (low + high) / 2.0;
        if curve(0.25, 0.25, mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    curve(0.1, 1.0, low)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(reveal: &mut Reveal, source: &str, from: Instant, ms: u64) -> Instant {
        let mut now = from;
        for _ in 0..ms / 16 {
            now += Duration::from_millis(16);
            reveal.tick(source, now);
        }
        now
    }

    #[test]
    fn holds_a_partial_word_then_releases_it() {
        let start = Instant::now();
        let mut reveal = Reveal::new("", true, start);
        reveal.set("", "one two thr", true, false, start);
        let now = run(&mut reveal, "one two thr", start, 300);
        assert_eq!(reveal.shown(), "one two ".len());
        run(&mut reveal, "one two thr", now, 200);
        assert_eq!(reveal.shown(), "one two thr".len());
    }

    #[test]
    fn paces_and_throttles() {
        let start = Instant::now();
        let source = "word ".repeat(200);
        let mut reveal = Reveal::new("", true, start);
        reveal.set("", &source, true, false, start);
        let mut now = start;
        let mut draws = 0;
        for _ in 0..25 {
            now += Duration::from_millis(16);
            draws += usize::from(reveal.tick(&source, now));
        }
        assert!(draws <= 7, "{draws}");
        assert!(reveal.shown() > 500 && reveal.shown() < source.len());
    }

    #[test]
    fn old_text_is_shown_at_once_and_never_fades() {
        let now = Instant::now();
        let reveal = Reveal::new("done", false, now);
        assert_eq!(reveal.shown(), 4);
        assert_eq!(Fade::settled(4).alpha(0, now), 1.0);
    }

    #[test]
    fn multibyte_text_never_splits() {
        let start = Instant::now();
        let source = "é中😀".repeat(100);
        let mut reveal = Reveal::new("", true, start);
        reveal.set("", &source, true, false, start);
        run(&mut reveal, &source, start, 2000);
        assert!(source.is_char_boundary(reveal.shown()));
    }

    #[test]
    fn a_word_waits_for_its_turn() {
        let start = Instant::now();
        let source = "word ".repeat(12);
        let mut reveal = Reveal::new("", true, start);
        reveal.set("", &source, true, false, start);
        // At 200 characters a second, a frame has room for less than a word.
        let (mut now, mut last, mut most) = (start, 0, 0);
        for _ in 0..12 {
            now += Duration::from_millis(8);
            reveal.tick(&source, now);
            most = most.max(reveal.pos - last);
            last = reveal.pos;
        }
        assert!(last > 0 && most <= 6, "{most} at once, {last} in all");
    }

    #[test]
    fn words_drawn_together_start_in_turn() {
        let start = Instant::now();
        let mut fade = Fade::settled(10);
        fade.record(40, start);
        assert_eq!(fade.alpha(9, start), 1.0);
        assert_eq!((fade.alpha(10, start), fade.alpha(30, start)), (0.0, 0.0));
        let soon = start + Duration::from_millis(120);
        let alphas = [10, 20, 30].map(|at| fade.alpha(at, soon));
        assert!(alphas[0] > alphas[1] && alphas[1] > alphas[2] && alphas[2] > 0.0);
        fade.record(40, start + FADE + PAINT);
        assert!(!fade.active());
    }
}
