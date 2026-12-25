//! Whether this process was starved while it was timed: how late its own thread
//! woke, and how much processor and graphics time everything else took.
//! The load average is not used, since it counts jobs that are waiting.

use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

/// An unloaded machine wakes a sleeper about 2 ms late, from timer coalescing.
const DELAY_P95_MS: f64 = 4.0;
/// All the performance cores of the machine the limits are set for. Fewer busy
/// cores than that leave one for a thread that also wakes on time.
const OTHER_CORES: f64 = 8.0;
const OTHER_GPU_PERCENT: f64 = 25.0;
const NAP: Duration = Duration::from_millis(4);

unsafe extern "C" {
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, flavor: i32, out: *mut u32, count: *mut u32) -> i32;
    fn getloadavg(out: *mut f64, count: i32) -> i32;
    fn pthread_set_qos_class_self_np(class: u32, priority: i32) -> i32;
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Load {
    /// 95th and 99th percentile lateness of a sleeping thread of this process.
    pub delay_p95_ms: f64,
    pub delay_p99_ms: f64,
    /// Cores kept busy by processes other than this one and the window server.
    pub other_cores: f64,
    /// Share of the time the GPU worked for them.
    pub other_gpu_percent: f64,
    /// Reported only: the load average and the busiest other processes.
    pub load_average: f64,
    pub busiest: Vec<String>,
}

impl Load {
    /// Why timings taken under this load cannot show that a screen is slow.
    pub fn starved(&self) -> Option<String> {
        let mut why = vec![];
        if self.delay_p95_ms > DELAY_P95_MS {
            why.push(format!("its thread woke {:.1} ms late", self.delay_p95_ms));
        }
        if self.other_cores > OTHER_CORES {
            why.push(format!("others kept {:.1} cores busy", self.other_cores));
        }
        if self.other_gpu_percent > OTHER_GPU_PERCENT {
            why.push(format!(
                "others used {:.0}% of the GPU",
                self.other_gpu_percent
            ));
        }
        (!why.is_empty()).then(|| format!("Starved: {}", why.join(", ")))
    }
}

/// Seconds of processor time the whole machine has spent working.
fn host_seconds() -> f64 {
    let mut ticks = [0u32; 4];
    let mut count = 4;
    // SAFETY: HOST_CPU_LOAD_INFO writes four counters, which `ticks` holds.
    let status = unsafe { host_statistics(mach_host_self(), 3, ticks.as_mut_ptr(), &mut count) };
    if status != 0 {
        return 0.0;
    }
    // User, system, idle and nice, in hundredths of a second.
    (ticks[0] as f64 + ticks[1] as f64 + ticks[3] as f64) / 100.0
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn load_average() -> f64 {
    let mut one = [0.0];
    // SAFETY: asks for one value into room for one.
    unsafe { getloadavg(one.as_mut_ptr(), 1) };
    one[0]
}

/// The processes but those two using the most of a processor, with the share.
fn busiest() -> Vec<String> {
    let me = std::process::id().to_string();
    output("ps", &["-A", "-r", "-o", "pid=,%cpu=,comm="])
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (pid, cpu) = (parts.next()?, parts.next()?.parse::<f64>().ok()?);
            let command = parts.collect::<Vec<_>>().join(" ");
            let name = command.rsplit('/').next()?.to_string();
            (pid != me && name != "WindowServer" && name != "ps" && cpu >= 20.0)
                .then(|| format!("{name} {cpu:.0}%"))
        })
        .take(5)
        .collect()
}

/// Seconds of processor time of this process and of the window server.
fn own_seconds() -> f64 {
    let me = std::process::id().to_string();
    output("ps", &["-A", "-o", "pid=,time=,comm="])
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (pid, time, command) = (parts.next()?, parts.next()?, parts.next()?);
            (pid == me || command.ends_with("WindowServer")).then(|| {
                // Minutes and seconds, with hours ahead of them when there are any.
                time.split(':').fold(0.0, |all, part| {
                    all * 60.0 + part.parse::<f64>().unwrap_or(0.0)
                })
            })
        })
        .sum()
}

/// Nanoseconds of GPU time taken so far by each process but those two.
fn gpu_times() -> HashMap<u32, f64> {
    let me = std::process::id();
    let text = output(
        "ioreg",
        &["-r", "-c", "AGXDeviceUserClient", "-d", "1", "-w", "0"],
    );
    let mut out: HashMap<u32, f64> = HashMap::new();
    let mut used = 0.0;
    for line in text.lines() {
        if line.contains("\"AppUsage\"") {
            used = line
                .split("\"accumulatedGPUTime\"=")
                .skip(1)
                .filter_map(|rest| {
                    rest.split(|c: char| !c.is_ascii_digit())
                        .next()?
                        .parse::<f64>()
                        .ok()
                })
                .sum();
        } else if let Some(rest) = line.split("\"IOUserClientCreator\" = \"pid ").nth(1) {
            let mut parts = rest.trim_end_matches('"').splitn(2, ", ");
            let pid = parts.next().and_then(|p| p.parse::<u32>().ok());
            if let Some(pid) = pid
                && pid != me
                && parts.next() != Some("WindowServer")
            {
                *out.entry(pid).or_default() += used;
            }
            used = 0.0;
        }
    }
    out
}

/// A measurement under way.
pub(crate) struct Watch {
    began: Instant,
    host: f64,
    own: f64,
    gpu: HashMap<u32, f64>,
    stop: Arc<AtomicBool>,
    probe: JoinHandle<Vec<f64>>,
}

impl Watch {
    pub fn start() -> Self {
        let (own, gpu) = (own_seconds(), gpu_times());
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let probe = std::thread::spawn(move || {
            // SAFETY: sets the class of this thread only, to user interactive.
            unsafe { pthread_set_qos_class_self_np(0x21, 0) };
            let mut late = vec![];
            while !done.load(Ordering::Relaxed) {
                let slept = Instant::now();
                std::thread::sleep(NAP);
                late.push(slept.elapsed().saturating_sub(NAP).as_secs_f64() * 1000.0);
            }
            late
        });
        Self {
            began: Instant::now(),
            host: host_seconds(),
            own,
            gpu,
            stop,
            probe,
        }
    }

    pub fn finish(self) -> Load {
        let (wall, host) = (self.began.elapsed().as_secs_f64(), host_seconds());
        self.stop.store(true, Ordering::Relaxed);
        let mut late = self.probe.join().unwrap_or_default();
        late.sort_by(f64::total_cmp);
        let at = |p: f64| {
            late.get((late.len() as f64 * p) as usize)
                .or(late.last())
                .copied()
                .unwrap_or(0.0)
        };
        let own = own_seconds() - self.own;
        // A process that came or went in between has nothing to subtract from.
        let gpu: f64 = gpu_times()
            .iter()
            .filter_map(|(pid, now)| Some((now - self.gpu.get(pid)?).max(0.0)))
            .sum();
        Load {
            delay_p95_ms: at(0.95),
            delay_p99_ms: at(0.99),
            other_cores: ((host - self.host - own) / wall).max(0.0),
            other_gpu_percent: 100.0 * gpu / 1e9 / wall,
            load_average: load_average(),
            busiest: busiest(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_neighbour_is_counted_and_a_quiet_one_is_not() {
        let quiet = Load {
            delay_p95_ms: 2.2,
            other_cores: 1.0,
            ..Load::default()
        };
        assert!(quiet.starved().is_none());
        for (delay, cores, gpu) in [(7.0, 1.0, 0.0), (2.2, 9.0, 0.0), (2.2, 1.0, 60.0)] {
            let load = Load {
                delay_p95_ms: delay,
                other_cores: cores,
                other_gpu_percent: gpu,
                ..Load::default()
            };
            assert!(load.starved().is_some());
        }
    }

    #[test]
    fn the_machine_counters_are_readable() {
        assert!(host_seconds() > 0.0);
        assert!(own_seconds() > 0.0);
    }
}
