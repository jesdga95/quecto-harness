//! The commands the session started in the background.

use crate::session::ProcEvent;
use client::Process;
use std::collections::BTreeMap;

/// The panel holds the same window of output the harness sends.
pub const TAIL_LINES: usize = 200;

#[derive(Default)]
pub struct ProcData {
    pub procs: Vec<Process>,
    /// The one the panel has open.
    pub open: String,
    /// Whole output by process, and whether it was cut.
    pub output: BTreeMap<String, (String, bool)>,
    pub errors: BTreeMap<String, String>,
}

impl ProcData {
    pub fn apply(&mut self, event: ProcEvent) {
        match event {
            ProcEvent::Start(proc) => {
                if !self.procs.iter().any(|p| p.id == proc.id) {
                    self.procs.push(proc);
                }
            }
            ProcEvent::Output {
                id,
                lines,
                bytes,
                truncated,
            } => {
                if let Some(p) = self.procs.iter_mut().find(|p| p.id == id) {
                    p.tail_cut |= truncated || p.tail.len() + lines.len() > TAIL_LINES;
                    p.tail.extend(lines);
                    let over = p.tail.len().saturating_sub(TAIL_LINES);
                    p.tail.drain(..over);
                    p.bytes = bytes;
                }
            }
            ProcEvent::End {
                id,
                status,
                exit_code,
                bytes,
                ended_at,
            } => {
                if let Some(p) = self.procs.iter_mut().find(|p| p.id == id) {
                    p.status = status;
                    p.exit_code = exit_code;
                    p.bytes = bytes;
                    p.ended_at = Some(ended_at);
                }
            }
        }
    }
}
