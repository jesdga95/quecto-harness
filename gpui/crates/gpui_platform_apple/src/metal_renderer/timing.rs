//! Fills in [`gpui::frame_timing`] from Metal's command buffers and drawables.

use block2::RcBlock;
use gpui::frame_timing::{FrameRecord, begin_record};
use objc2::runtime::ProtocolObject;
use objc2_metal::{MTLCommandBuffer, MTLDrawable};
use objc2_quartz_core::CAMetalDrawable;
use std::{
    ptr,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    /// The clock Metal's GPU and present times are on.
    fn CACurrentMediaTime() -> f64;
}

pub(super) type Record = Arc<Mutex<FrameRecord>>;

/// Call just before the command buffer is committed.
pub(super) fn watch_gpu(
    commands: &ProtocolObject<dyn MTLCommandBuffer>,
    started: Instant,
    drawable_wait: Duration,
) -> Record {
    let record = begin_record();
    let cpu = started.elapsed().saturating_sub(drawable_wait);
    // SAFETY: Reads the host clock.
    let committed = unsafe { CACurrentMediaTime() };
    record
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .timing
        .cpu = cpu;

    let filled = record.clone();
    let block = RcBlock::new(
        move |commands: ptr::NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            // SAFETY: Metal passes the completed buffer, which outlives the handler.
            let commands = unsafe { commands.as_ref() };
            let (start, end) = (commands.GPUStartTime(), commands.GPUEndTime());
            let mut record = filled.lock().unwrap_or_else(PoisonError::into_inner);
            record.timing.gpu = Duration::from_secs_f64((end - start).max(0.));
            record.timing.to_gpu_end = cpu + Duration::from_secs_f64((end - committed).max(0.));
            record.gpu_done = true;
        },
    );
    // SAFETY: Metal copies the block, which only holds the record.
    unsafe { commands.addCompletedHandler(RcBlock::as_ptr(&block)) };
    record
}

/// Call before the drawable is presented.
pub(super) fn watch_present(record: Record, drawable: &ProtocolObject<dyn CAMetalDrawable>) {
    record
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .awaiting_present = true;
    let block = RcBlock::new(
        move |drawable: ptr::NonNull<ProtocolObject<dyn MTLDrawable>>| {
            // SAFETY: Metal passes the drawable it is reporting on.
            let shown = unsafe { drawable.as_ref() }.presentedTime();
            let mut record = record.lock().unwrap_or_else(PoisonError::into_inner);
            record.timing.presented = (shown > 0.).then_some(shown);
            record.awaiting_present = false;
        },
    );
    let drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(drawable);
    // SAFETY: Metal copies the block, which only holds the record.
    unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&block)) };
}
