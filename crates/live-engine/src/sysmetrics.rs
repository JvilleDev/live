//! Process-level CPU and memory metrics (real measurements from Windows).

use std::time::Instant;
use windows::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
};

pub struct ProcSampler {
    last_wall: Instant,
    last_cpu_100ns: u64,
    cpus: f32,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn cpu_time_100ns() -> Option<u64> {
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: pseudo-handle of the current process; out-params are valid.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).ok()? };
    Some(ft(k) + ft(u))
}

impl ProcSampler {
    pub fn new() -> Self {
        Self {
            last_wall: Instant::now(),
            last_cpu_100ns: cpu_time_100ns().unwrap_or(0),
            cpus: std::thread::available_parallelism().map(|n| n.get() as f32).unwrap_or(1.0),
        }
    }

    /// CPU usage of this process since the previous call, as % of the whole machine.
    pub fn cpu_pct(&mut self) -> Option<f32> {
        let now = cpu_time_100ns()?;
        let wall = self.last_wall.elapsed().as_secs_f64();
        let used = now.saturating_sub(self.last_cpu_100ns) as f64 / 1e7;
        self.last_wall = Instant::now();
        self.last_cpu_100ns = now;
        (wall > 0.0).then(|| (used / wall / self.cpus as f64 * 100.0) as f32)
    }

    pub fn working_set_mb() -> Option<f32> {
        let mut pmc = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        // SAFETY: pmc is a valid, correctly sized out-struct.
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).ok()? };
        Some(pmc.WorkingSetSize as f32 / 1024.0 / 1024.0)
    }
}
