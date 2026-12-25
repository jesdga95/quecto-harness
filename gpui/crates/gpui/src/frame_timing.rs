//! Timestamps of each rendered frame, for tests and benchmarks of a real window.

use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Records kept before the oldest is dropped.
const CAPACITY: usize = 100_000;
/// How long a record waits for its drawable to be shown.
const PRESENT_WAIT: Duration = Duration::from_millis(500);

/// The times of one rendered frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTiming {
    /// From the start of layout to the commit of the GPU work, without the wait for a
    /// drawable. A frame drawn again without layout counts from the start of encoding.
    pub cpu: Duration,
    /// How long the GPU worked.
    pub gpu: Duration,
    /// From the start of layout to the end of the GPU work.
    pub to_gpu_end: Duration,
    /// When the frame reached the screen, in seconds on the display's media clock. None
    /// for an offscreen frame and for one that was never shown.
    pub presented: Option<f64>,
}

/// A frame still being worked on. The renderer fills it in.
#[doc(hidden)]
#[derive(Default)]
pub struct FrameRecord {
    /// The times known so far.
    pub timing: FrameTiming,
    /// Set once the GPU has finished.
    pub gpu_done: bool,
    /// Set while a drawable has yet to report when it was shown.
    pub awaiting_present: bool,
    created: Option<Instant>,
}

static RECORDS: Mutex<VecDeque<Arc<Mutex<FrameRecord>>>> = Mutex::new(VecDeque::new());

thread_local! {
    static DRAW_STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn mark_draw_start() {
    DRAW_STARTED.set(Some(Instant::now()));
}

/// When layout of the frame now being rendered began on this thread.
#[doc(hidden)]
pub fn take_draw_start() -> Option<Instant> {
    DRAW_STARTED.take()
}

/// Adds a frame for [`take`] to return once it is complete.
#[doc(hidden)]
pub fn begin_record() -> Arc<Mutex<FrameRecord>> {
    let record = Arc::new(Mutex::new(FrameRecord {
        created: Some(Instant::now()),
        ..Default::default()
    }));
    let mut records = RECORDS.lock().unwrap_or_else(PoisonError::into_inner);
    if records.len() == CAPACITY {
        records.pop_front();
    }
    records.push_back(record.clone());
    record
}

/// Removes and returns the finished frames, oldest first.
pub fn take() -> Vec<FrameTiming> {
    let mut records = RECORDS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut finished = Vec::new();
    while let Some(record) = records.front() {
        let record = record.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = record
            .created
            .is_some_and(|created| created.elapsed() > PRESENT_WAIT);
        if !record.gpu_done || (record.awaiting_present && !waited) {
            break;
        }
        finished.push(record.timing);
        drop(record);
        records.pop_front();
    }
    finished
}
