//! How busy the whole computer is, as Windows reports it. `None` means not measured.

use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::FILETIME,
        System::{
            Performance::{
                PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    },
    core::{PCWSTR, w},
};

#[derive(Debug, Default, Clone, Copy)]
pub struct PcStats {
    pub cpu_pct: Option<f32>,
    pub ram_used_mb: Option<u64>,
    pub ram_total_mb: Option<u64>,
    /// The busiest 3D engine, as Task Manager counts it.
    pub gpu_pct: Option<f32>,
}

/// Keep one and ask it about once a second: usage is what happened since the previous call, so the
/// first answer has none.
pub struct PcSampler {
    /// `(busy, total)` processor time.
    cpu: Option<(u64, u64)>,
    gpu: Option<GpuCounter>,
}

impl Default for PcSampler {
    fn default() -> Self {
        Self { cpu: cpu_times(), gpu: GpuCounter::open() }
    }
}

impl PcSampler {
    pub fn sample(&mut self) -> PcStats {
        let now = cpu_times();
        let cpu_pct = self.cpu.zip(now).and_then(|((busy0, total0), (busy, total))| {
            let total = total.checked_sub(total0).filter(|t| *t > 0)?;
            Some((busy.saturating_sub(busy0) as f64 / total as f64 * 100.0) as f32)
        });
        self.cpu = now;
        let ram = memory();
        PcStats { cpu_pct, ram_used_mb: ram.map(|r| r.0), ram_total_mb: ram.map(|r| r.1), gpu_pct: self.gpu.as_mut().and_then(GpuCounter::read) }
    }
}

fn cpu_times() -> Option<(u64, u64)> {
    let ticks = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the three out-params are valid for the call.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    // Kernel time includes the idle time.
    let total = ticks(kernel) + ticks(user);
    Some((total.saturating_sub(ticks(idle)), total))
}

/// `(used, total)` physical memory in MiB.
fn memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a correctly sized out-struct.
    unsafe { GlobalMemoryStatusEx(&mut status).ok()? };
    Some(((status.ullTotalPhys - status.ullAvailPhys) >> 20, status.ullTotalPhys >> 20))
}

/// The "GPU Engine" performance counter, one instance per process and engine.
struct GpuCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl GpuCounter {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: no data source (live values); `query` is a valid out-param.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut this = Self { query, counter: PDH_HCOUNTER::default() };
        // SAFETY: an open query, a static path and a valid out-param.
        let added = unsafe { PdhAddEnglishCounterW(this.query, w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage"), 0, &mut this.counter) };
        // SAFETY: the query is open.
        (added == 0 && unsafe { PdhCollectQueryData(this.query) } == 0).then_some(this)
    }

    fn read(&mut self) -> Option<f32> {
        let (mut bytes, mut count) = (0u32, 0u32);
        // SAFETY: the query and counter are open; without a buffer only the sizes are written.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 || PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) != PDH_MORE_DATA {
                return None;
            }
        }
        // Words, so that the items are aligned. The names follow them in the same buffer.
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: the buffer holds `bytes`, as asked for.
        if unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items)) } != 0 {
            return None;
        }
        // SAFETY: PDH wrote `count` items at the start of the buffer, which outlives the slice.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        busiest(items.iter().filter_map(|item| {
            if !matches!(item.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
                return None;
            }
            // SAFETY: a NUL-terminated name inside the buffer, and the value was asked as a double.
            unsafe { Some((item.szName.to_string().ok()?, item.FmtValue.Anonymous.doubleValue)) }
        }))
    }
}

impl Drop for GpuCounter {
    fn drop(&mut self) {
        // SAFETY: opened by `open` and closed once; this also frees the counter.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// Add up the processes of each engine (names are `pid_N_luid_..._eng_N_engtype_3D`) and take the
/// busiest one.
fn busiest(instances: impl Iterator<Item = (String, f64)>) -> Option<f32> {
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (name, value) in instances {
        let engine = name.splitn(3, '_').nth(2).unwrap_or(&name).to_string();
        *engines.entry(engine).or_default() += value;
    }
    engines.into_values().reduce(f64::max).map(|v| v.clamp(0.0, 100.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_add_up_per_engine() {
        let instance = |pid: u32, adapter: u32, value: f64| (format!("pid_{pid}_luid_0x0_{adapter}_phys_0_eng_0_engtype_3D"), value);
        assert_eq!(busiest([instance(1, 1, 30.0), instance(2, 1, 25.0), instance(1, 2, 40.0)].into_iter()), Some(55.0));
        assert_eq!(busiest(std::iter::empty()), None);
    }

    #[test]
    fn memory_and_processor_are_measured() {
        let mut sampler = PcSampler::default();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let stats = sampler.sample();
        assert!(stats.ram_used_mb.unwrap() <= stats.ram_total_mb.unwrap());
        assert!((0.0..=100.0).contains(&stats.cpu_pct.unwrap()));
    }
}
