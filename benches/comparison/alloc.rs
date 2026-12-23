//! Counting global allocator used to report heap usage ("peak memory where it can be measured").
//!
//! It is installed for the whole bench binary, so every crate pays the same small cost (one relaxed
//! atomic load per allocation while tracking is off). Tracking is switched on only around the
//! one-shot memory probes, never inside a timed criterion loop.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};

pub struct Counting;

static ENABLED: AtomicBool = AtomicBool::new(false);
static CURRENT: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

#[inline]
fn add(n: usize) {
    if ENABLED.load(Relaxed) {
        let cur = CURRENT.fetch_add(n as isize, Relaxed) + n as isize;
        PEAK.fetch_max(cur, Relaxed);
    }
}
#[inline]
fn sub(n: usize) {
    if ENABLED.load(Relaxed) {
        CURRENT.fetch_sub(n as isize, Relaxed);
    }
}

// SAFETY: every method forwards to `System` with the same arguments; the counters it updates
// first never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        add(l.size());
        System.alloc_zeroed(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        sub(l.size());
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        sub(l.size());
        add(new);
        System.realloc(p, l, new)
    }
}

/// Start tracking; the baseline is "bytes live now" = 0.
pub fn start() {
    CURRENT.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    ENABLED.store(true, Relaxed);
}
pub fn stop() {
    ENABLED.store(false, Relaxed);
}
/// Bytes allocated (net of frees) since `start()`.
pub fn current() -> i64 {
    CURRENT.load(Relaxed) as i64
}
/// Highest `current()` seen since `start()`.
pub fn peak() -> i64 {
    PEAK.load(Relaxed) as i64
}
