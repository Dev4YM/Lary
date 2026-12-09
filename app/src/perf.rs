//! Timing counters for Lary's own work, for benchmarks: with `LARY_PERF=1`
//! in the environment, how often each marked piece of work ran and how long
//! it took (total and longest) is printed every 10 seconds to stderr and
//! written to `perf.txt` in Lary's folder. Off, a mark costs one load of a
//! flag. See `docs/building.md` (Benchmarks).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);

#[derive(Default, Clone, Copy)]
struct Stat {
    n: u64,
    total: Duration,
    max: Duration,
}

fn stats() -> &'static Mutex<HashMap<&'static str, Stat>> {
    static S: OnceLock<Mutex<HashMap<&'static str, Stat>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Turn the counters on when `LARY_PERF` is set (once, at start).
pub fn init() {
    if std::env::var("LARY_PERF").map(|v| !v.is_empty() && v != "0").unwrap_or(false) {
        ON.store(true, Ordering::Relaxed);
        let _ = std::thread::Builder::new().name("lary-perf".into()).spawn(|| loop {
            std::thread::sleep(Duration::from_secs(10));
            let text = report();
            eprintln!("{text}");
            let _ = std::fs::write(lary_core::store::data_root().join("perf.txt"), &text);
        });
    }
}

/// Whether the counters are on (a benchmark is running).
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A piece of work being timed: counted when dropped.
pub struct Mark(&'static str, Instant);

/// Time the work from here to the end of the scope: `let _m = perf::mark("…");`.
pub fn mark(name: &'static str) -> Option<Mark> {
    ON.load(Ordering::Relaxed).then(|| Mark(name, Instant::now()))
}

impl Drop for Mark {
    fn drop(&mut self) {
        let d = self.1.elapsed();
        if let Ok(mut s) = stats().lock() {
            let e = s.entry(self.0).or_default();
            e.n += 1;
            e.total += d;
            e.max = e.max.max(d);
        }
    }
}

/// The memory this process holds for itself, in bytes (its private bytes:
/// what Task Manager's "Memory" comes from). 0 where it can't be read.
pub fn private_bytes() -> u64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_working_set: usize,
            working_set: usize,
            quota_peak_paged: usize,
            quota_paged: usize,
            quota_peak_nonpaged: usize,
            quota_nonpaged: usize,
            pagefile: usize,
            peak_pagefile: usize,
            private: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
        // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX of the size given.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
            return c.private as u64;
        }
    }
    0
}

/// Everything counted since the last report, the costliest first.
fn report() -> String {
    let mut rows: Vec<(&'static str, Stat)> = match stats().lock() {
        Ok(mut s) => s.drain().collect(),
        Err(_) => Vec::new(),
    };
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.total));
    let mut out = format!("perf (last 10 s), memory {} MB: work, times, total ms, longest ms\n", private_bytes() / (1024 * 1024));
    for (name, s) in rows {
        out.push_str(&format!("  {name:<28} {:>7} {:>9.1} {:>8.1}\n", s.n, s.total.as_secs_f64() * 1000.0, s.max.as_secs_f64() * 1000.0));
    }
    out
}
