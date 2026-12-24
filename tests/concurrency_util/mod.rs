//! Helpers of `tests/concurrency.rs`: time bounds, the deadlock watchdog, the `Gate` a native
//! function blocks on, the child-process runner and a counting global allocator.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::{mpsc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use jsonata2rust::{Document, Expression, Scratch};

/// Worker threads per test (the machine running the suite may be small).
pub const THREADS: usize = if cfg!(miri) { 4 } else { 8 };

/// `n` iterations, or a token amount under Miri.
pub fn iters(n: usize) -> usize {
    if cfg!(miri) {
        (n / 100).clamp(1, 3)
    } else {
        n
    }
}

/// Upper bound for a wait of about `secs` seconds in an optimised build: 10 times that in a
/// debug build, and multiplied by `J2R_TEST_TIME_SCALE` (a whole number, default 1). Only used to
/// detect a hang: correct runs finish far sooner.
pub fn time_bound(secs: u64) -> Duration {
    let scale: u64 = std::env::var("J2R_TEST_TIME_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
    let miri = if cfg!(miri) { 200 } else { 1 };
    Duration::from_secs(secs * scale * miri * if cfg!(debug_assertions) { 10 } else { 1 })
}

/// Run `f` on a helper thread; fail if it does not finish within `time_bound(secs)`.
pub fn guarded<F: FnOnce() + Send + 'static>(secs: u64, f: F) {
    let bound = time_bound(secs);
    let (tx, rx) = mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            f();
            let _ = tx.send(());
        })
        .unwrap();
    match rx.recv_timeout(bound) {
        Ok(()) => h.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            // the body panicked: surface its panic
            if let Err(p) = h.join() {
                std::panic::resume_unwind(p);
            }
            unreachable!("the body ended without reporting")
        }
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("deadlock suspected: the test did not finish within {bound:?}"),
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A gate a native function waits at: `pass` announces the caller and blocks until `open`.
pub struct Gate {
    /// (threads that arrived, open)
    state: Mutex<(usize, bool)>,
    cv: Condvar,
}

impl Gate {
    pub const fn new() -> Gate {
        Gate { state: Mutex::new((0, false)), cv: Condvar::new() }
    }
    /// Announce arrival, then wait until the gate is open.
    pub fn pass(&self) {
        let mut g = lock(&self.state);
        g.0 += 1;
        self.cv.notify_all();
        while !g.1 {
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
    /// Announce arrival without waiting.
    pub fn announce(&self) {
        let mut g = lock(&self.state);
        g.0 += 1;
        self.cv.notify_all();
    }
    /// Wait until `n` threads have arrived; `false` after `timeout`.
    pub fn wait_arrived(&self, n: usize, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        let mut g = lock(&self.state);
        loop {
            if g.0 >= n {
                return true;
            }
            let now = Instant::now();
            if now >= end {
                return false;
            }
            g = self.cv.wait_timeout(g, end - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    pub fn open(&self) {
        lock(&self.state).1 = true;
        self.cv.notify_all();
    }
    pub fn is_open(&self) -> bool {
        lock(&self.state).1
    }
    pub fn arrived(&self) -> usize {
        lock(&self.state).0
    }
}

/// Opens the gate when dropped, so a failing test never leaves a thread blocked in it.
pub struct OpenOnDrop(pub &'static Gate);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// A gate native: `$name("wait")` blocks in `$gate` and then returns `"released"`; any other
/// argument returns `"fast"` at once.
#[macro_export]
macro_rules! gate_native {
    ($f:ident, $gate:ident) => {
        fn $f<'x>(
            ctx: &mut jsonata2rust::api::Ctx<'x>,
            a: &[jsonata2rust::Value<'x>],
        ) -> jsonata2rust::error::Result<jsonata2rust::Value<'x>> {
            match a.first().and_then(|v| v.as_str()) {
                Some("wait") => {
                    $gate.pass();
                    Ok(ctx.arena.str("released"))
                }
                _ => Ok(ctx.arena.str("fast")),
            }
        }
    };
}

/// Result of an evaluation as text: the JSON, `undefined`, or `ERR <code>`.
pub fn ev(e: &Expression, d: &Document, s: &mut Scratch) -> String {
    match e.evaluate(d, s) {
        Ok(v) if v.is_undefined() => "undefined".to_string(),
        Ok(v) => v.to_json_string().unwrap_or_else(|er| format!("WRITE-ERR {}", er.code)),
        Err(er) => format!("ERR {}", er.code),
    }
}

/// Like [`ev`] for `serde_json` input.
pub fn ev_serde(e: &Expression, j: &serde_json::Value, s: &mut Scratch) -> String {
    match e.evaluate_serde(j, s) {
        Ok(v) if v.is_undefined() => "undefined".to_string(),
        Ok(v) => v.to_json_string().unwrap_or_else(|er| format!("WRITE-ERR {}", er.code)),
        Err(er) => format!("ERR {}", er.code),
    }
}

/// Like [`ev`] with bindings.
pub fn ev_with(e: &Expression, d: &Document, b: &jsonata2rust::Bindings, s: &mut Scratch) -> String {
    match e.evaluate_with(d, b, s) {
        Ok(v) if v.is_undefined() => "undefined".to_string(),
        Ok(v) => v.to_json_string().unwrap_or_else(|er| format!("WRITE-ERR {}", er.code)),
        Err(er) => format!("ERR {}", er.code),
    }
}

const CHILD_ENV: &str = "J2R_CONCURRENCY_CHILD";

/// Run `body` in a child process (this binary, filtered to `test_name`) with the counting
/// allocator switched on; fail if the child fails or does not run the test.
pub fn isolated(test_name: &str, body: impl FnOnce()) {
    if std::env::var(CHILD_ENV).as_deref() == Ok(test_name) {
        COUNTING.store(true, Relaxed);
        body();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, test_name)
        .output()
        .expect("spawn the child test process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "child process failed ({}):\n{stdout}\n{stderr}", out.status);
    assert!(stdout.contains("1 passed"), "the child did not run `{test_name}`:\n{stdout}");
    for line in stdout.lines().filter(|l| l.starts_with("memory:")) {
        println!("{line}");
    }
}

// ---------------------------------------------------------------------------------------------
// counting allocator (only counts in a child started by `isolated`)
// ---------------------------------------------------------------------------------------------

static COUNTING: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicIsize = AtomicIsize::new(0);

/// Live heap bytes counted since the child started (all threads).
pub fn live_bytes() -> isize {
    LIVE.load(Relaxed)
}

pub struct Counting;

// SAFETY: every method forwards to `System` with the same arguments; the counter it updates
// never allocates.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            LIVE.fetch_add(l.size() as isize, Relaxed);
        }
        // SAFETY: forwarded unchanged.
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            LIVE.fetch_add(l.size() as isize, Relaxed);
        }
        // SAFETY: forwarded unchanged.
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        if COUNTING.load(Relaxed) {
            LIVE.fetch_sub(l.size() as isize, Relaxed);
        }
        // SAFETY: forwarded unchanged.
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            LIVE.fetch_add(new as isize - l.size() as isize, Relaxed);
        }
        // SAFETY: forwarded unchanged.
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
}

/// Marker in the message of the panics the tests raise on purpose (the hook below stays quiet
/// about them).
pub const PANIC_MARK: &str = "j2r-concurrency-test-panic";

/// Install (once) a panic hook that does not print the panics the tests raise on purpose.
pub fn quiet_test_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let p = info.payload();
            let msg = p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str()));
            if msg.is_some_and(|m| m.contains(PANIC_MARK)) {
                return;
            }
            prev(info)
        }));
    });
}
