//! Tiny system monitor: CPU, RAM, our own footprint and free disk, read straight from Win32 (no extra crates).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    lo: u32,
    hi: u32,
}
impl FileTime {
    fn v(self) -> u64 {
        ((self.hi as u64) << 32) | self.lo as u64
    }
}

#[repr(C)]
struct MemStatusEx {
    length: u32,
    load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page: u64,
    avail_page: u64,
    total_virt: u64,
    avail_virt: u64,
    avail_ext: u64,
}

#[repr(C)]
struct ProcMem {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    q_peak_paged: usize,
    q_paged: usize,
    q_peak_nonpaged: usize,
    q_nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
}

unsafe extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(b: *mut MemStatusEx) -> i32;
    fn GetCurrentProcess() -> isize;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn CloseHandle(h: isize) -> i32;
    fn K32GetProcessMemoryInfo(h: isize, p: *mut ProcMem, cb: u32) -> i32;
    fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
}

/// Busy percentage from two (idle, kernel, user) samples; kernel time already includes idle time.
pub fn cpu_percent(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> f32 {
    let idle = cur.0.saturating_sub(prev.0) as f32;
    let total = (cur.1.saturating_sub(prev.1) + cur.2.saturating_sub(prev.2)) as f32;
    if total <= 0.0 { 0.0 } else { ((total - idle) / total * 100.0).clamp(0.0, 100.0) }
}

/// Private (committed) memory of a process in bytes.
fn private_bytes(handle: isize) -> u64 {
    let mut m = ProcMem { cb: std::mem::size_of::<ProcMem>() as u32, page_faults: 0, peak_ws: 0, ws: 0, q_peak_paged: 0, q_paged: 0, q_peak_nonpaged: 0, q_nonpaged: 0, pagefile: 0, peak_pagefile: 0 };
    // SAFETY: `m` is a correctly sized, writable PROCESS_MEMORY_COUNTERS.
    if unsafe { K32GetProcessMemoryInfo(handle, &mut m, m.cb) } != 0 { m.pagefile as u64 } else { 0 }
}

fn pid_private_bytes(pid: u32) -> u64 {
    // PROCESS_QUERY_LIMITED_INFORMATION
    // SAFETY: plain Win32 handle open/close.
    unsafe {
        let h = OpenProcess(0x1000, 0, pid);
        if h == 0 {
            return 0;
        }
        let b = private_bytes(h);
        CloseHandle(h);
        b
    }
}

pub struct Sampler {
    last: Instant,
    prev_cpu: Option<(u64, u64, u64)>,
    pub cpu: f32,
    pub cpu_hist: VecDeque<f32>,
    pub ram_used: u64,
    pub ram_total: u64,
    /// This window / the session daemon, private bytes.
    pub window_bytes: u64,
    pub daemon_bytes: u64,
    pub disk_free: u64,
    pub disk_total: u64,
    daemon_pid: Option<u32>,
    ticks: u32,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            last: Instant::now() - Duration::from_secs(10),
            prev_cpu: None,
            cpu: 0.0,
            cpu_hist: VecDeque::with_capacity(61),
            ram_used: 0,
            ram_total: 0,
            window_bytes: 0,
            daemon_bytes: 0,
            disk_free: 0,
            disk_total: 0,
            daemon_pid: None,
            ticks: 0,
        }
    }

    /// Sample at most once per second. Only called while the stats are shown.
    pub fn tick(&mut self) {
        let gap = self.last.elapsed();
        if gap < Duration::from_secs(1) {
            return;
        }
        if gap > Duration::from_secs(5) {
            // Not sampled for a while (the stats were hidden): the old graph would be stitched to the new one.
            self.prev_cpu = None;
            self.cpu_hist.clear();
        }
        self.last = Instant::now();
        let (mut i, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: out-pointers are valid FileTime structs.
        if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } != 0 {
            let cur = (i.v(), k.v(), u.v());
            if let Some(p) = self.prev_cpu {
                self.cpu = cpu_percent(p, cur);
                if self.cpu_hist.len() >= 60 {
                    self.cpu_hist.pop_front();
                }
                self.cpu_hist.push_back(self.cpu);
            }
            self.prev_cpu = Some(cur);
        }
        let mut m = MemStatusEx { length: std::mem::size_of::<MemStatusEx>() as u32, load: 0, total_phys: 0, avail_phys: 0, total_page: 0, avail_page: 0, total_virt: 0, avail_virt: 0, avail_ext: 0 };
        // SAFETY: `m` is correctly sized and `length` is set.
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            self.ram_total = m.total_phys;
            self.ram_used = m.total_phys.saturating_sub(m.avail_phys);
        }
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        self.window_bytes = private_bytes(unsafe { GetCurrentProcess() });

        if self.ticks % 10 == 0 {
            self.daemon_pid = std::fs::read_to_string(crate::proto::daemon_json())
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| v["pid"].as_u64())
                .map(|p| p as u32);
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            let wide: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
            let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
            // SAFETY: `wide` is NUL-terminated; out-pointers are valid u64s.
            if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) } != 0 {
                self.disk_free = avail;
                self.disk_total = total;
            }
        }
        self.ticks = self.ticks.wrapping_add(1);
        self.daemon_bytes = self.daemon_pid.map(pid_private_bytes).unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_from_deltas() {
        // 100 ticks total, 75 idle -> 25% busy (kernel includes idle)
        assert!((cpu_percent((0, 0, 0), (75, 80, 20)) - 25.0).abs() < 0.01);
        assert_eq!(cpu_percent((5, 10, 10), (5, 10, 10)), 0.0); // no time passed
        assert_eq!(cpu_percent((0, 0, 0), (100, 100, 0)), 0.0); // all idle
    }

    #[test]
    fn sampler_reads_real_numbers() {
        let mut s = Sampler::new();
        s.tick();
        assert!(s.ram_total > 0 && s.ram_used > 0 && s.ram_used <= s.ram_total);
        assert!(s.window_bytes > 0);
        assert!(s.disk_total > 0);
    }
}
