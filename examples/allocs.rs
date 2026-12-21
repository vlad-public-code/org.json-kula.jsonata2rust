//! Where does one steady-state evaluation allocate from the system allocator?
//!
//! `cargo run --release --example allocs -- '<jsonata>' [items|orders|numbers|analytical]`
//!
//! Warms up, then evaluates once with allocation tracing on and prints each distinct call site
//! (the first jsonata2rust frames of the backtrace) with its count and bytes.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;

struct Tracing;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static LOG: std::cell::RefCell<Vec<(String, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

// SAFETY: forwards to the system allocator; the tracing only reads thread-local flags and, while
// `BUSY` is set (so its own allocations are not traced), records a backtrace.
unsafe impl GlobalAlloc for Tracing {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        trace(l.size());
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        trace(n);
        System.realloc(p, l, n)
    }
}

fn trace(size: usize) {
    let on = ON.try_with(|c| c.get()).unwrap_or(false);
    if !on || BUSY.try_with(|c| c.replace(true)).unwrap_or(true) {
        return;
    }
    let bt = std::backtrace::Backtrace::force_capture().to_string();
    let mut frames: Vec<String> = Vec::new();
    for line in bt.lines() {
        let l = line.trim();
        if l.contains("jsonata2rust::") && !l.contains("allocs::") && !l.starts_with("at ") {
            let name = l.split_once(": ").map(|x| x.1).unwrap_or(l);
            frames.push(name.to_string());
            if frames.len() == 4 {
                break;
            }
        }
    }
    let key = frames.join("  <-  ");
    let _ = LOG.try_with(|v| v.borrow_mut().push((key, size)));
    let _ = BUSY.try_with(|c| c.set(false));
}

#[global_allocator]
static A: Tracing = Tracing;

fn main() {
    use jsonata2rust::{CompileOptions, Engine, Scratch};
    let a: Vec<String> = std::env::args().skip(1).collect();
    let expr = a.first().expect("expression").clone();
    let input = a.get(1).cloned().unwrap_or_else(|| "items".into());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/inputs");
    let bytes = std::fs::read(dir.join(format!("{input}.json"))).unwrap();
    let engine = Engine::new();
    let e = engine.compile_with(&expr, CompileOptions::default()).expect("compile");
    let doc = engine.parse_json(&bytes).unwrap();
    let mut sc = Scratch::new();
    for _ in 0..50 {
        e.evaluate(&doc, &mut sc).unwrap();
    }
    ON.with(|c| c.set(true));
    e.evaluate(&doc, &mut sc).unwrap();
    ON.with(|c| c.set(false));
    let log = LOG.with(|l| std::mem::take(&mut *l.borrow_mut()));
    let mut by: HashMap<String, (usize, usize)> = HashMap::new();
    for (k, s) in &log {
        let e = by.entry(k.clone()).or_default();
        e.0 += 1;
        e.1 += s;
    }
    let mut v: Vec<_> = by.into_iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("{} system allocations in one evaluation", log.len());
    for (k, (n, bytes)) in v.iter().take(25) {
        println!("{n:5} x  {bytes:7} B  {k}");
    }
}
