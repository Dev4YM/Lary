//! Lary holds no more memory than it has a use for.
//!
//! Its window is drawn by a browser engine (WebView2), which by itself
//! keeps what it has freed for a long time: a window that streams long
//! chats would hold hundreds of MB of nothing.
//!
//! - The engine is started so that it collects its garbage sooner
//!   ([`engine_args`]): half the window's memory in a long chat, for a few
//!   percent of its time.
//! - When another program has been in front for a little while, the engine
//!   is put at its low-memory level (its pages go on running: chats keep
//!   streaming) and Lary's own heap gives its unused pages back; the moment
//!   Lary is in front again the engine is back to normal ([`tick`]).
//!
//! Windows only; elsewhere the system's web view looks after itself.

use std::cell::Cell;
use std::time::{Duration, Instant};

use dioxus::desktop::DesktopContext;

/// How long another program is in front before memory is given back: a
/// glance at another window and back changes nothing.
const AWAY_AFTER: Duration = Duration::from_secs(20);

thread_local! {
    static AWAY_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    static LOW: Cell<bool> = const { Cell::new(false) };
    /// A level held by a benchmark (`LARY_PERF`), whatever is in front.
    static HELD: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The switches the window's engine starts with.
///
/// `--js-flags=--optimize-for-size` has the engine keep its heap near what
/// is in use, collecting sooner, where it would otherwise let garbage pile
/// up between rare collections: measured on two long chats streaming side
/// by side, the window's memory went from 575 MB to 305 MB, at rest from
/// 545 MB to 285 MB (`LARY_ENGINE_PLAIN=1` leaves it out, to compare).
/// `LARY_DEVTOOLS_PORT` opens the engine's DevTools protocol, for tests.
pub fn engine_args() -> String {
    let mut args = Vec::new();
    if std::env::var_os("LARY_ENGINE_PLAIN").is_none() {
        args.push("--js-flags=--optimize-for-size".to_string());
    }
    if let Some(port) = std::env::var("LARY_DEVTOOLS_PORT").ok().filter(|p| !p.is_empty()) {
        args.push(format!("--remote-debugging-port={port}"));
    }
    args.join(" ")
}

/// Once a second on the window's thread, and at once when the window takes
/// focus: sets the level that fits what is in front.
pub fn tick(desktop: &DesktopContext) {
    let want = match HELD.with(|h| h.get()) {
        Some(low) => low,
        None if in_front() => {
            AWAY_SINCE.with(|a| a.set(None));
            false
        }
        None => {
            let since = AWAY_SINCE.with(|a| {
                let s = a.get().unwrap_or_else(Instant::now);
                a.set(Some(s));
                s
            });
            LOW.with(|l| l.get()) || since.elapsed() >= AWAY_AFTER
        }
    };
    if want != LOW.with(|l| l.get()) {
        LOW.with(|l| l.set(want));
        apply(desktop, want);
    }
}

/// Benchmarks: hold a level (`Some(low)`), or let [`tick`] decide again.
pub fn hold(low: Option<bool>) {
    HELD.with(|h| h.set(low));
}

#[cfg(windows)]
fn apply(desktop: &DesktopContext, low: bool) {
    use dioxus::desktop::wry::{MemoryUsageLevel, WebViewExtWindows};
    let _m = crate::perf::mark(if low { "memory: given back" } else { "memory: back to normal" });
    let _ = desktop.webview.set_memory_usage_level(if low { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal });
    if low {
        trim_heap();
    }
}

#[cfg(not(windows))]
fn apply(_desktop: &DesktopContext, _low: bool) {}

/// Whether the window in front is one of Lary's (its own, a page of its
/// browser, a dialog it opened).
#[cfg(windows)]
fn in_front() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    }
    let mut pid = 0u32;
    // SAFETY: plain calls; no window in front leaves `pid` 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid == std::process::id()
}

#[cfg(not(windows))]
fn in_front() -> bool {
    crate::notify::is_focused()
}

/// Lary's own heaps give the pages they no longer use back to the system.
#[cfg(windows)]
fn trim_heap() {
    #[repr(C)]
    struct Info {
        version: u32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn HeapSetInformation(heap: isize, class: i32, info: *const Info, len: usize) -> i32;
    }
    /// `HeapOptimizeResources`.
    const OPTIMIZE: i32 = 3;
    let info = Info { version: 1, flags: 0 };
    // SAFETY: a HEAP_OPTIMIZE_RESOURCES_INFORMATION of the size given; no
    // heap named means every heap of the process.
    unsafe { HeapSetInformation(0, OPTIMIZE, &info, std::mem::size_of::<Info>()) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_engine_collects_sooner_unless_told_not_to() {
        // (One test: the two cases share the environment.)
        std::env::remove_var("LARY_ENGINE_PLAIN");
        std::env::remove_var("LARY_DEVTOOLS_PORT");
        assert_eq!(super::engine_args(), "--js-flags=--optimize-for-size");
        std::env::set_var("LARY_DEVTOOLS_PORT", "9333");
        assert_eq!(super::engine_args(), "--js-flags=--optimize-for-size --remote-debugging-port=9333");
        std::env::set_var("LARY_ENGINE_PLAIN", "1");
        assert_eq!(super::engine_args(), "--remote-debugging-port=9333");
        std::env::remove_var("LARY_ENGINE_PLAIN");
        std::env::remove_var("LARY_DEVTOOLS_PORT");
    }
}
