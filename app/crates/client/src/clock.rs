//! The clock the logic reads, which a capture or a test can freeze.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const REAL: i64 = i64::MIN;
static FROZEN: AtomicI64 = AtomicI64::new(REAL);

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    match FROZEN.load(Ordering::Relaxed) {
        REAL => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64),
        ms => ms,
    }
}

/// Holds the clock at an instant, or lets it run again with None.
pub fn freeze(ms: Option<i64>) {
    FROZEN.store(ms.unwrap_or(REAL), Ordering::Relaxed);
}

/// Moves a frozen clock forward.
pub fn advance(ms: i64) {
    let _ = FROZEN.try_update(Ordering::Relaxed, Ordering::Relaxed, |t| {
        (t != REAL).then(|| t + ms)
    });
}
