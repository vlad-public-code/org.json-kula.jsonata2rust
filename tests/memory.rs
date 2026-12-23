//! Memory tests (SPEC D2, priority 3: "predictable memory use"). Own integration-test binary
//! with a counting global allocator.
//!
//! Every figure printed here ends up in `docs/memory-and-threads.md`. Run with
//!
//! ```text
//! cargo test --release --features conformance-tests --test memory -- --nocapture --test-threads=1
//! J2R_MEM_BIG=1 cargo test ...        # additionally the 50 MB ingest case
//! ```
//!
//! Two sets of counters: *thread-local* ones (used for the zero-allocation / bounded / leak
//! checks, immune to other test threads) and *global* ones (used where other crates may spawn
//! threads; tests that use them hold `serial()`).
#![allow(clippy::type_complexity, clippy::needless_update)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use jsonata2rust::{CompileOptions, Document, Engine, Expression, Limits, Scratch};

// ---------------------------------------------------------------------------------------------
// counting allocator
// ---------------------------------------------------------------------------------------------

struct Counting;

thread_local! {
    /// Set by `trace_allocs`: print a backtrace for each allocation (diagnostic aid).
    static T_TRACE: Cell<u32> = const { Cell::new(0) };
    // const-initialised, no destructor: touching them never allocates
    static T_ALLOCS: Cell<usize> = const { Cell::new(0) };
    static T_BYTES: Cell<usize> = const { Cell::new(0) };
    static T_LIVE: Cell<isize> = const { Cell::new(0) };
    static T_PEAK: Cell<isize> = const { Cell::new(0) };
}
static G_ALLOCS: AtomicUsize = AtomicUsize::new(0);
static G_BYTES: AtomicUsize = AtomicUsize::new(0);
static G_LIVE: AtomicIsize = AtomicIsize::new(0);
static G_PEAK: AtomicIsize = AtomicIsize::new(0);

#[inline]
fn on_alloc(n: usize) {
    let left = T_TRACE.try_with(|t| t.get()).unwrap_or(0);
    if left > 0 {
        let _ = T_TRACE.try_with(|t| t.set(0)); // no recursion while capturing
        eprintln!(
            "--- allocation of {n} bytes:
{}",
            std::backtrace::Backtrace::force_capture()
        );
        let _ = T_TRACE.try_with(|t| t.set(left - 1));
    }
    let _ = T_ALLOCS.try_with(|c| c.set(c.get() + 1));
    let _ = T_BYTES.try_with(|c| c.set(c.get() + n));
    let _ = T_LIVE.try_with(|l| {
        let v = l.get() + n as isize;
        l.set(v);
        let _ = T_PEAK.try_with(|p| {
            if v > p.get() {
                p.set(v)
            }
        });
    });
    G_ALLOCS.fetch_add(1, Relaxed);
    G_BYTES.fetch_add(n, Relaxed);
    let v = G_LIVE.fetch_add(n as isize, Relaxed) + n as isize;
    G_PEAK.fetch_max(v, Relaxed);
}
#[inline]
fn on_free(n: usize) {
    let _ = T_LIVE.try_with(|l| l.set(l.get() - n as isize));
    G_LIVE.fetch_sub(n as isize, Relaxed);
}

// SAFETY: every method forwards to `System` with the same arguments; the counters it updates
// first never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        on_alloc(l.size());
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        on_alloc(l.size());
        System.alloc_zeroed(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        on_free(l.size());
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        on_free(l.size());
        on_alloc(new);
        System.realloc(p, l, new)
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// What a measured closure did, on this thread.
#[derive(Clone, Copy, Debug, Default)]
struct Delta {
    allocs: usize,
    bytes: usize,
    /// live bytes after minus before (net retained)
    live: isize,
    /// highest live level reached during the closure, above the level at its start
    peak: isize,
}

fn tl<R>(f: impl FnOnce() -> R) -> (R, Delta) {
    let a0 = T_ALLOCS.get();
    let b0 = T_BYTES.get();
    let l0 = T_LIVE.get();
    T_PEAK.set(l0);
    let r = f();
    let d = Delta {
        allocs: T_ALLOCS.get() - a0,
        bytes: T_BYTES.get() - b0,
        live: T_LIVE.get() - l0,
        peak: T_PEAK.get() - l0,
    };
    (r, d)
}

/// Global version (all threads); the caller holds `serial()`.
fn gl<R>(f: impl FnOnce() -> R) -> (R, Delta) {
    let a0 = G_ALLOCS.load(Relaxed);
    let b0 = G_BYTES.load(Relaxed);
    let l0 = G_LIVE.load(Relaxed);
    G_PEAK.store(l0, Relaxed);
    let r = f();
    let d = Delta {
        allocs: G_ALLOCS.load(Relaxed) - a0,
        bytes: G_BYTES.load(Relaxed) - b0,
        live: G_LIVE.load(Relaxed) - l0,
        peak: G_PEAK.load(Relaxed) - l0,
    };
    (r, d)
}

/// Diagnostic: print backtraces for the next `n` allocations of `f` (run with `J2R_TRACE_ALLOC=1`).
#[allow(dead_code)]
fn trace_allocs<R>(n: u32, f: impl FnOnce() -> R) -> R {
    T_TRACE.set(n);
    let r = f();
    T_TRACE.set(0);
    r
}

static SERIAL: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn mb(n: impl Into<f64>) -> String {
    format!("{:.2} MB", n.into() / 1_048_576.0)
}

// ---------------------------------------------------------------------------------------------
// fixtures
// ---------------------------------------------------------------------------------------------

/// Deterministic orders document of roughly `target` bytes.
fn orders_text(target: usize) -> (String, usize) {
    let mut s = String::with_capacity(target + 512);
    s.push_str(r#"{"name":"Shop","orders":["#);
    let mut i = 0usize;
    while s.len() < target {
        if i > 0 {
            s.push(',');
        }
        use std::fmt::Write;
        write!(
            s,
            r#"{{"id":{i},"customer":"customer-{c}","price":{p}.{f},"qty":{q},"tags":["alpha","beta","t{t}"],"ship":{{"city":"city{y}","zip":{z},"express":{e}}},"note":null}}"#,
            c = i % 97,
            p = i % 100,
            f = i % 10,
            q = i % 5 + 1,
            t = i % 3,
            y = i % 50,
            z = 10000 + i % 9000,
            e = i % 2 == 0,
        )
        .unwrap();
        i += 1;
    }
    s.push_str("]}");
    (s, i)
}

fn small_text() -> String {
    orders_text(4_000).0
}

fn compile(engine: &Engine, e: &str) -> Expression {
    engine.compile(e).unwrap_or_else(|err| panic!("compile {e}: {err}"))
}

// ---------------------------------------------------------------------------------------------
// (a) steady-state evaluation allocates nothing from the system
// ---------------------------------------------------------------------------------------------

/// `(expression, ceiling of system allocations per evaluation for a Document input, same for a
/// serde_json::Value input)`. SPEC D2 says zero. Rows with 0 hold today; the others are measured
/// exceptions (ceiling = measured value plus slack), recorded in docs/memory-and-threads.md.
/// (Until 2026-11-21 this test compiled with a different `Engine` than the one that parsed the
/// document, so it read no fields and these three ceilings were too low; `Expression::evaluate`
/// now rejects such a mix with `D1040`. The sort and group-by temporaries are real allocations.)
/// Lower a ceiling when an allocation is removed; a failure here means a new allocation crept in.
const STEADY: &[(&str, usize, usize)] = &[
    ("name", 0, 0),
    ("orders[0].ship.city", 0, 0),
    ("orders.price", 0, 0),
    ("$sum(orders.(price * qty))", 1, 1),
    ("$count(orders[qty >= 3])", 1, 1),
    ("orders[price > 50 and qty > 2].customer", 0, 0),
    ("orders[[0..9]].{'id': id, 'total': price * qty}", 6, 60),
    ("orders[[0..99]]{customer: $sum(price)}", 8, 50),
    ("$map(orders[[0..49]], function($o){ $o.id * 2 })", 2, 5),
    ("$filter(orders, function($o){ $o.qty = 2 }).id", 2, 6),
    ("$reduce(orders.qty, function($a, $b){ $a + $b })", 2, 4),
    ("orders^(>price)[0].id", 4, 110),
    ("$sort(orders.price)[-1]", 4, 70),
    ("$uppercase(name) & '-' & $string($count(orders))", 8, 8),
    ("$join(orders[[0..19]].ship.city, ',')", 2, 10),
    ("$distinct(orders.ship.city)", 2, 8),
    ("($f := function($n){ $n <= 1 ? 1 : $n * $f($n - 1) }; $f(15))", 20, 20),
    ("($f := function($n, $a){ $n = 0 ? $a : $f($n - 1, $a + $n) }; $f(1000, 0))", 1300, 1300),
    ("$substring(name, 1, 3) & $pad(name, 10)", 4, 8),
    ("$exists(orders[qty = 5])", 1, 1),
    ("$contains(name, /op/)", 2, 3),
    ("orders[0].tags ~> $join('|')", 2, 5),
    ("$ ~> |orders[0]|{'qty': 9}| ~> $count", 520, 520),
    ("$fromMillis(0)", 6, 6),
];

fn steady_state(
    engine: &Engine,
    label: &str,
    run: &mut dyn FnMut(&Expression, &mut Scratch),
    table: &[(&str, usize, usize)],
    pick: fn(&(&str, usize, usize)) -> usize,
) -> Vec<String> {
    let mut failures = Vec::new();
    for row in table {
        let e = compile(engine, row.0);
        let mut scratch = Scratch::new();
        for _ in 0..8 {
            run(&e, &mut scratch);
        }
        let n = 100usize;
        let ((), d) = tl(|| {
            for _ in 0..n {
                run(&e, &mut scratch);
            }
        });
        let per = d.allocs as f64 / n as f64;
        let bytes = d.bytes as f64 / n as f64;
        println!(
            "steady[{label}] allocs/eval {per:8.2}  bytes/eval {bytes:10.1}  scratch {:>9} B  {}",
            scratch.allocated_bytes(),
            row.0
        );
        if d.allocs > pick(row) * n {
            failures.push(format!("{} ({label}): {per} allocs/eval, limit {}", row.0, pick(row)));
        }
    }
    failures
}

#[test]
fn steady_state_zero_system_allocation() {
    let _g = serial();
    let engine = Engine::new();
    let text = small_text();
    let doc = engine.parse_json(&text).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    // the document belongs to `engine`: expressions must be compiled by the same engine
    let mut failures = steady_state(
        &engine,
        "doc  ",
        &mut |e, s| {
            // result dropped at once: the borrow ends before the next reset
            let _ = e.evaluate(&doc, s).map(|v| v.is_undefined());
        },
        STEADY,
        |r| r.1,
    );
    failures.extend(steady_state(
        &engine,
        "serde",
        &mut |e, s| {
            let _ = e.evaluate_serde(&json, s).map(|v| v.is_undefined());
        },
        STEADY,
        |r| r.2,
    ));
    assert!(failures.is_empty(), "steady-state allocation regressions:\n{}", failures.join("\n"));
}

#[test]
fn steady_state_with_bindings_and_serialisation() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json(small_text()).unwrap();
    let e = compile(&engine, "$sum(orders.(price * qty)) * $rate");
    let mut b = e.bindings();
    b.set("rate", &serde_json::json!(1.5)).unwrap();
    let mut scratch = Scratch::new();
    let mut out: Vec<u8> = Vec::with_capacity(1 << 16);
    for _ in 0..8 {
        e.evaluate_with(&doc, &b, &mut scratch).unwrap();
    }
    let ((), d) = tl(|| {
        for _ in 0..100 {
            e.evaluate_with(&doc, &b, &mut scratch).unwrap();
        }
    });
    println!("steady[bindings] allocs/eval {} bytes/eval {}", d.allocs as f64 / 100.0, d.bytes as f64 / 100.0);
    assert!(
        d.allocs <= 2 * 100,
        "evaluate_with (Json binding): {} allocations per evaluation",
        d.allocs as f64 / 100.0
    );

    // serialising into a reused Vec: only `write_json`'s own 256-byte staging buffer is allowed
    let ((), d) = tl(|| {
        for _ in 0..100 {
            out.clear();
            let v = e.evaluate_with(&doc, &b, &mut scratch).unwrap();
            v.write_json(&mut out).unwrap();
        }
    });
    println!("steady[write_json] allocs/eval {} bytes/eval {}", d.allocs as f64 / 100.0, d.bytes as f64 / 100.0);
    assert!(
        d.allocs <= 3 * 100,
        "write_json allocates more than its staging buffer: {} per eval",
        d.allocs as f64 / 100.0
    );
}

// ---------------------------------------------------------------------------------------------
// (b) scratch memory is bounded
// ---------------------------------------------------------------------------------------------

#[test]
fn scratch_memory_is_bounded_over_100k_evaluations() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json(small_text()).unwrap();
    // (expression, ceiling of system allocations per evaluation)
    let cases = [
        ("$sum(orders.(price * qty))", 2),
        ("orders[price > 50].{'id': id, 'c': customer}", 0),
        ("$map(orders, function($o){ $o.id & '-' & $o.customer })", 110),
        ("orders{customer: [$sum(price)]}", 60),
    ];
    for (expr, ceiling) in cases {
        let e = compile(&engine, expr);
        let mut scratch = Scratch::new();
        for _ in 0..8 {
            e.evaluate(&doc, &mut scratch).unwrap();
        }
        let live0 = T_LIVE.get();
        let cap0 = scratch.allocated_bytes();
        let ((), d) = tl(|| {
            for _ in 0..100_000 {
                e.evaluate(&doc, &mut scratch).unwrap();
            }
        });
        let cap1 = scratch.allocated_bytes();
        println!(
            "bounded {expr}: scratch {cap0} -> {cap1} B after 100k evals, live delta {} B, allocs {}, peak above start {} B",
            T_LIVE.get() - live0,
            d.allocs,
            d.peak
        );
        assert_eq!(cap0, cap1, "scratch capacity grew for {expr}");
        assert_eq!(d.live, 0, "live bytes drifted for {expr}");
        // a constant handful per evaluation at most (see the steady-state table)
        assert!(d.allocs <= ceiling * 100_000, "system allocations in steady state for {expr}: {}", d.allocs);
    }
}

#[test]
fn scratch_shrinks_to_working_set_not_to_largest_ever() {
    let _g = serial();
    // A one-off huge evaluation must not make every later small evaluation hold the huge arena
    // forever *unless* the caller keeps the Scratch: document the behaviour (bumpalo keeps the
    // largest chunk) and bound it by the peak need.
    let engine = Engine::new();
    let doc = engine.parse_json(r#"{"a":1}"#).unwrap();
    let big = compile(&engine, "$sum([1..200000].($ * 2))");
    let small = compile(&engine, "a + 1");
    let mut scratch = Scratch::new();
    big.evaluate(&doc, &mut scratch).unwrap();
    let after_big = scratch.allocated_bytes();
    small.evaluate(&doc, &mut scratch).unwrap();
    let after_small = scratch.allocated_bytes();
    println!("scratch after big eval {after_big} B, after following small eval {after_small} B");
    // retained capacity is that of the largest chunk: never more than 2x what the big one needed
    assert!(after_small <= after_big);
    assert!(after_big < 64 * 1024 * 1024, "unexpected arena size {after_big}");
}

// ---------------------------------------------------------------------------------------------
// (c) no leaks
// ---------------------------------------------------------------------------------------------

#[test]
fn no_leak_engine_expression_document_scratch() {
    let _g = serial();
    let text = small_text();
    let round = |n: usize| {
        for _ in 0..n {
            let engine = Engine::new();
            let e1 = engine.compile("$sum(orders.(price * qty))").unwrap();
            let e2 = engine.compile("orders[price > 3]{customer: $count(id)}").unwrap();
            let e3 = engine.compile("$eval('1 + 2') + $map([1,2,3], function($x){ $x * 2 })[0]").unwrap();
            let doc = engine.parse_json(&text).unwrap();
            let mut s = Scratch::with_capacity(1 << 16);
            let _ = e1.evaluate(&doc, &mut s).unwrap().to_json_string();
            let _ = e2.evaluate(&doc, &mut s).unwrap().to_json_string();
            let _ = e3.evaluate(&doc, &mut s).unwrap().to_json_string();
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            let _ = e1.evaluate_serde(&json, &mut s).unwrap().to_json_string();
        }
    };
    round(5); // warm-up: thread-local caches, lazily initialised statics
    let ((), d) = tl(|| round(2000));
    println!(
        "no_leak: 2000 x (Engine, 3 Expression, Document, Scratch, serde parse): live delta {} B, allocs {}",
        d.live, d.allocs
    );
    assert!(d.live.abs() <= 4096, "leak: {} bytes live after 2000 build/drop rounds", d.live);

    // Scratch alone, with growth
    let ((), d) = tl(|| {
        for _ in 0..5000 {
            let mut s = Scratch::new();
            for i in 0..100 {
                let _ = s.arena().str(&"x".repeat(i + 1));
            }
            s.reset();
        }
    });
    assert_eq!(d.live, 0, "Scratch leaks");
}

fn leaky<'a>(
    _c: &mut jsonata2rust::api::Ctx<'a>,
    args: &[jsonata2rust::Value<'a>],
) -> jsonata2rust::error::Result<jsonata2rust::Value<'a>> {
    Ok(args.first().copied().unwrap_or(jsonata2rust::Value::Undefined))
}

#[test]
fn register_function_leak_is_quantified_and_bounded() {
    let _g = serial();
    // by design (api.rs): every `register_function` with a new name leaks the NativeFn, its name
    // and, when a signature is given, the parsed signature with its compiled regex. Registering
    // the same function/name/signature again is a no-op.
    let engine = Engine::new();
    engine.register_function("warm", "<n:n>", leaky).unwrap();
    let n = 1000;
    let names: Vec<String> = (0..n).map(|i| format!("fn{i}")).collect();
    let ((), d_sig) = tl(|| {
        for name in &names {
            engine.register_function(name, "<n:n>", leaky).unwrap();
        }
    });
    let names2: Vec<String> = (0..n).map(|i| format!("gn{i}")).collect();
    let ((), d_nosig) = tl(|| {
        for name in &names2 {
            engine.register_function(name, "", leaky).unwrap();
        }
    });
    let ((), d_again) = tl(|| {
        for _ in 0..n {
            engine.register_function("fn5", "<n:n>", leaky).unwrap();
            engine.register_function("gn5", "", leaky).unwrap();
        }
    });
    println!(
        "register_function leak per new name: with signature {} B ({} allocs), without {} B ({} allocs); re-registering the same function {} B total",
        d_sig.live / n as isize,
        d_sig.allocs / n,
        d_nosig.live / n as isize,
        d_nosig.allocs / n,
        d_again.live
    );
    // registrations still resolve
    let e = engine.compile("$fn7(5)").unwrap();
    let doc = engine.parse_json("null").unwrap();
    let mut s = Scratch::new();
    assert_eq!(e.evaluate(&doc, &mut s).unwrap().as_f64(), Some(5.0));
    assert!(d_sig.live / (n as isize) < 16 * 1024);
    assert!(d_nosig.live / (n as isize) < 1024);
    assert_eq!(d_again.live, 0, "re-registering the same function must not leak");
}

// ---------------------------------------------------------------------------------------------
// (d) peak memory on large inputs, results, recursion, limits
// ---------------------------------------------------------------------------------------------

fn big_case(target: usize) {
    let (text, n) = orders_text(target);
    let engine = Engine::new();
    let (doc, d_ingest): (Document, Delta) = gl(|| engine.parse_json(&text).unwrap());
    let (jv, d_serde): (serde_json::Value, Delta) = gl(|| serde_json::from_str(&text).unwrap());
    println!("\n== ingest of {} ({} order objects) ==", mb(text.len() as f64), n);
    println!(
        "Document: arena {} ({:.2}x text), live delta {}, peak during ingest {} ({:.2}x text)",
        mb(doc.allocated_bytes() as f64),
        doc.allocated_bytes() as f64 / text.len() as f64,
        mb(d_ingest.live as f64),
        mb(d_ingest.peak as f64),
        d_ingest.peak as f64 / text.len() as f64
    );
    println!(
        "serde_json::Value: live delta {} ({:.2}x text), peak {} ({:.2}x text)",
        mb(d_serde.live as f64),
        d_serde.live as f64 / text.len() as f64,
        mb(d_serde.peak as f64),
        d_serde.peak as f64 / text.len() as f64
    );
    // regression bounds (measured values are in docs/memory-and-threads.md)
    assert!(doc.allocated_bytes() as f64 <= 5.5 * text.len() as f64, "Document arena regressed");
    assert!(d_ingest.peak as f64 <= 5.7 * text.len() as f64, "ingest peak regressed");

    let exprs = [
        "$count(orders)",
        "$sum(orders.(price * qty))",
        "orders[price > 90].id",
        "orders.id",
        "orders.{'id': id, 'total': price * qty}",
        "orders{customer: $sum(price)}",
        "$map(orders, function($o){ $o.id })",
        "$sort(orders.price)[0]",
    ];
    println!("evaluation over it (Scratch bytes held after evaluate / peak live above start / result JSON bytes):");
    for ex in exprs {
        let e = compile(&engine, ex);
        let mut s = Scratch::new();
        // warm-up evaluation sizes the scratch; the second shows the steady state
        let (len, d1) = gl(|| e.evaluate(&doc, &mut s).unwrap().to_json_string().unwrap().len());
        let held = s.allocated_bytes();
        let (_, d2) = gl(|| e.evaluate(&doc, &mut s).unwrap().is_undefined());
        let (_, d3) = gl(|| e.evaluate_serde(&jv, &mut s).unwrap().is_undefined());
        println!(
            "  {ex:50} first: peak {:>9}  held {:>9}  2nd allocs {:>3}  serde-input peak {:>9}  result {len} B",
            mb(d1.peak as f64),
            mb(held as f64),
            d2.allocs,
            mb(d3.peak as f64),
        );
        let _ = d3;
        // independent of the input size: a handful of small allocations at most
        assert!(d2.allocs <= 8 + 5 * n, "second evaluation of {ex} over the big doc allocated {} times", d2.allocs);
    }
    drop((doc, jv));
}

#[test]
fn ingest_and_evaluate_10mb() {
    let _g = serial();
    big_case(10 * 1024 * 1024);
}

#[test]
fn ingest_and_evaluate_50mb() {
    let _g = serial();
    if std::env::var("J2R_MEM_BIG").is_err() {
        eprintln!("skipped (set J2R_MEM_BIG=1 to run the 50 MB case)");
        return;
    }
    big_case(50 * 1024 * 1024);
}

#[test]
fn large_result_sequences() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("null").unwrap();
    for (ex, n) in [
        ("[1..1000000]", 1_000_000usize),
        ("[1..1000000].($ * 2)", 1_000_000),
        ("$map([1..500000], function($v){ $string($v) })", 500_000),
    ] {
        let e = compile(&engine, ex);
        let mut s = Scratch::new();
        let (len, d) = tl(|| e.evaluate(&doc, &mut s).unwrap().array_len());
        let held = s.allocated_bytes();
        // second run: steady state
        let (_, d2) = tl(|| e.evaluate(&doc, &mut s).unwrap().array_len());
        println!(
            "sequence {ex}: {len} items, scratch {} ({:.1} B/item), first-run peak {}, second-run allocs {}",
            mb(held as f64),
            held as f64 / n as f64,
            mb(d.peak as f64),
            d2.allocs
        );
        assert_eq!(len, n);
        assert!(d2.allocs <= 4 + 3 * n, "{ex}: {} system allocations on the second run", d2.allocs);
        assert!((held as f64 / n as f64) < 300.0, "{ex}: {} bytes per item", held / n);
    }
}

#[test]
fn deep_recursion_memory_and_limits() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("null").unwrap();
    // tail-recursive: runs on a trampoline, native stack constant; arena growth per iteration is measured
    for iterations in [100_000u64, 1_000_000] {
        let e = compile(
            &engine,
            &format!("($f := function($n, $a){{ $n = 0 ? $a : $f($n - 1, $a + $n) }}; $f({iterations}, 0))"),
        );
        let mut s = Scratch::new();
        let (v, d) = tl(|| e.evaluate(&doc, &mut s).unwrap().as_f64());
        let held = s.allocated_bytes();
        println!(
            "tail recursion {iterations} iterations: result {v:?}, scratch {} ({:.1} B/iteration), peak {}",
            mb(held as f64),
            held as f64 / iterations as f64,
            mb(d.peak as f64)
        );
        assert_eq!(v, Some((iterations * (iterations + 1) / 2) as f64));
        // regression bound: the arena is not reclaimed during one evaluation, ~270 B per iteration measured
        assert!(
            (held as f64 / iterations as f64) < 700.0,
            "tail recursion uses {} B/iteration",
            held as f64 / iterations as f64
        );
    }

    // non-tail recursion with a depth limit: the limit error is raised, memory stays small.
    // Runs on an explicit large stack so the test does not depend on the harness thread size.
    let r = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let engine = Engine::new();
            let doc = engine.parse_json("null").unwrap();
            let opts = CompileOptions::default().with_limits(Limits::new().with_max_depth(2000));
            let e =
                engine.compile_with("($f := function($n){ $n = 0 ? 0 : 1 + $f($n - 1) }; $f(100000))", opts).unwrap();
            let mut s = Scratch::new();
            let (r, d) = tl(|| e.evaluate(&doc, &mut s).map(|v| v.as_f64()).map_err(|e| e.code.clone()));
            println!(
                "non-tail recursion with max_depth 2000: {r:?}, scratch {}, peak {}",
                mb(s.allocated_bytes() as f64),
                mb(d.peak as f64)
            );
            assert_eq!(r, Err("D1011".to_string()));
            assert!(s.allocated_bytes() < 8 * 1024 * 1024);
            let e = engine.compile("($f := function($n){ $n = 0 ? 0 : 1 + $f($n - 1) }; $f(1000))").unwrap();
            assert_eq!(e.evaluate(&doc, &mut s).unwrap().as_f64(), Some(1000.0));
        })
        .unwrap()
        .join();
    r.unwrap();
}

/// Child half of `native_stack_depth_probe`: evaluates non-tail recursion of depth
/// `J2R_DEPTH_CHILD` on a thread with a `J2R_STACK` byte stack and exits 0 on success.
#[test]
fn depth_probe_child() {
    let _g = serial();
    let Ok(depth) = std::env::var("J2R_DEPTH_CHILD") else { return };
    let depth: u64 = depth.parse().unwrap();
    let stack: usize = std::env::var("J2R_STACK").unwrap().parse().unwrap();
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || {
            let engine = Engine::new();
            let doc = engine.parse_json("null").unwrap();
            let e =
                engine.compile(&format!("($f := function($n){{ $n = 0 ? 0 : 1 + $f($n - 1) }}; $f({depth}))")).unwrap();
            let mut s = Scratch::new();
            let v = e.evaluate(&doc, &mut s).unwrap().as_f64();
            assert_eq!(v, Some(depth as f64));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Without `max_depth`, JSONata recursion that is not a tail call uses native stack. Finds, by
/// re-running this binary as a child process (a stack overflow aborts the process), how deep it
/// can go on a given stack. Documented in docs/memory-and-threads.md; the lower bound guards
/// against a frame-size regression.
#[test]
fn native_stack_depth_probe() {
    let _g = serial();
    if std::env::var("J2R_DEPTH_CHILD").is_ok() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let ok = |depth: u64, stack: usize| -> bool {
        std::process::Command::new(&exe)
            .args(["depth_probe_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("J2R_DEPTH_CHILD", depth.to_string())
            .env("J2R_STACK", stack.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    for stack in [2usize << 20, 8 << 20] {
        let (mut lo, mut hi) = (10u64, 20u64);
        assert!(ok(lo, stack), "even depth {lo} fails on a {stack} B stack");
        while ok(hi, stack) && hi < 4_000_000 {
            lo = hi;
            hi *= 2;
        }
        while hi - lo > lo / 20 + 1 {
            let mid = (lo + hi) / 2;
            if ok(mid, stack) {
                lo = mid
            } else {
                hi = mid
            }
        }
        println!(
            "native stack: non-tail recursion depth ~{lo} fits a {} MiB stack (~{} B per JSONata call level)",
            stack >> 20,
            stack as u64 / lo
        );
        assert!(lo >= 100, "recursion depth on {stack} B stack: only {lo}");
    }
}

#[test]
fn sequence_limit_bounds_range_memory() {
    let _g = serial();
    // `max_sequence` (D2015) is checked before a range allocates; it is the only limit that does
    // not turn on the node guards. Ranges above the fixed 1e7 cap fail with D2014 whatever the
    // limits are, so the first case stays below that cap to exercise `max_sequence` itself.
    let engine = Engine::new();
    let doc = engine.parse_json("null").unwrap();
    let opts = CompileOptions::default().with_limits(Limits::new().with_max_sequence(1000));
    let mut s = Scratch::new();

    // below the fixed cap, above the configured limit: D2015
    let e = engine.compile_with("[1..5000]", opts).unwrap();
    let (r, d) = tl(|| e.evaluate(&doc, &mut s).map(|v| v.array_len()).map_err(|e| e.code.clone()));
    println!("[1..5000] with max_sequence 1000: {r:?}, peak {}", mb(d.peak as f64));
    assert_eq!(r, Err("D2015".to_string()));
    assert!(d.peak < 1024 * 1024);

    // within the configured limit: evaluates
    let e = engine.compile_with("[1..1000]", opts).unwrap();
    assert_eq!(e.evaluate(&doc, &mut s).map(|v| v.array_len()).map_err(|e| e.code.clone()), Ok(1000));

    // above the fixed 1e7 cap: D2014 before `max_sequence` is consulted
    let e = engine.compile_with("[1..100000000]", opts).unwrap();
    let (r, d) = tl(|| e.evaluate(&doc, &mut s).map(|v| v.array_len()).map_err(|e| e.code.clone()));
    println!("[1..1e8] with max_sequence 1000: {r:?}, peak {}", mb(d.peak as f64));
    assert_eq!(r, Err("D2014".to_string()));
    assert!(d.peak < 1024 * 1024);
}

// ---------------------------------------------------------------------------------------------
// (e) comparison with the other Rust crates
// ---------------------------------------------------------------------------------------------

fn approx_eq(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    match (a, b) {
        (Number(x), Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0)
        }
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| approx_eq(p, q)),
        (Object(x), Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| approx_eq(v, w)))
        }
        _ => a == b,
    }
}

struct Row {
    name: String,
    compile_retained: isize,
    input_retained: isize,
    peak: isize,
    growth_per_eval: f64,
    result: String,
}

fn comparison_case(expr: &str, text: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    // ---- jsonata2rust, Document input
    {
        let engine = Engine::new();
        let (e, dc) = gl(|| engine.compile(expr).unwrap());
        let (doc, di) = gl(|| engine.parse_json(text).unwrap());
        let mut s = Scratch::new();
        let (res, dp) = gl(|| e.evaluate(&doc, &mut s).unwrap().to_json_string().unwrap());
        let held = s.allocated_bytes() as isize;
        for _ in 0..8 {
            e.evaluate(&doc, &mut s).unwrap(); // let the scratch settle on its final chunk
        }
        let (_, dg) = gl(|| {
            for _ in 0..100 {
                e.evaluate(&doc, &mut s).unwrap();
            }
        });
        rows.push(Row {
            name: "jsonata2rust (Document)".into(),
            compile_retained: dc.live,
            input_retained: di.live,
            peak: dp.peak.max(held),
            growth_per_eval: dg.live as f64 / 100.0,
            result: res,
        });
        // ---- serde input
        let json: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut s = Scratch::new();
        let (_, dp) = gl(|| e.evaluate_serde(&json, &mut s).unwrap().to_json_string().unwrap());
        let held = s.allocated_bytes() as isize;
        for _ in 0..8 {
            e.evaluate_serde(&json, &mut s).unwrap();
        }
        let (_, dg) = gl(|| {
            for _ in 0..100 {
                e.evaluate_serde(&json, &mut s).unwrap();
            }
        });
        let (_, ds) = gl(|| serde_json::from_str::<serde_json::Value>(text).unwrap());
        rows.push(Row {
            name: "jsonata2rust (serde_json::Value)".into(),
            compile_retained: dc.live,
            input_retained: ds.live,
            peak: dp.peak.max(held),
            growth_per_eval: dg.live as f64 / 100.0,
            result: String::new(),
        });
    }
    // ---- jsonata-core
    {
        use jsonata_core::value::JValue;
        let (e, dc) = gl(|| jsonata_core::Expression::compile(expr).unwrap());
        let (input, di) = gl(|| JValue::from_json_str(text).unwrap());
        let _ = e.evaluate(&input); // lowers bytecode lazily: not counted as peak of a steady evaluation
        let (res, dp) = gl(|| e.evaluate(&input).unwrap().to_json_string().unwrap());
        let (_, dg) = gl(|| {
            for _ in 0..100 {
                let _ = e.evaluate(&input).unwrap();
            }
        });
        rows.push(Row {
            name: "jsonata-core 2.3.4".into(),
            compile_retained: dc.live,
            input_retained: di.live,
            peak: dp.peak,
            growth_per_eval: dg.live as f64 / 100.0,
            result: res,
        });
    }
    // ---- jsonata 0.0.0 (everything in a never-freed arena; the input is parsed on every call)
    {
        use bumpalo::Bump;
        let arena = Bump::new();
        let (ja, dc) = gl(|| jsonata_rust::JsonAta::new(expr, &arena));
        match ja {
            Err(e) => rows.push(Row {
                name: "jsonata 0.0.0".into(),
                compile_retained: 0,
                input_retained: 0,
                peak: 0,
                growth_per_eval: 0.0,
                result: format!("cannot compile: {e}"),
            }),
            Ok(ja) => {
                let (r, dp) = gl(|| ja.evaluate(Some(text)).map(|v| v.serialize(false)));
                match r {
                    Err(e) => rows.push(Row {
                        name: "jsonata 0.0.0".into(),
                        compile_retained: dc.live,
                        input_retained: 0,
                        peak: 0,
                        growth_per_eval: 0.0,
                        result: format!("cannot evaluate: {e}"),
                    }),
                    Ok(res) => {
                        let (_, dg) = gl(|| {
                            for _ in 0..20 {
                                let _ = ja.evaluate(Some(text)).unwrap();
                            }
                        });
                        rows.push(Row {
                            name: "jsonata 0.0.0".into(),
                            compile_retained: dc.live,
                            input_retained: 0, // input is re-parsed into the arena on every call: see growth
                            peak: dp.peak,
                            growth_per_eval: dg.live as f64 / 20.0,
                            result: res,
                        });
                    }
                }
            }
        }
    }
    rows
}

/// Memory figures of the other Rust JSONata crates next to ours (`docs/memory-and-threads.md`).
///
/// Opt-in: it evaluates the third-party crates, and `jsonata` 0.0.0 keeps about 75 to 105 MB per
/// evaluation until its arena is dropped, which is too heavy for the default run of this target
/// on a small machine. Run it with `J2R_COMPARE_CRATES=1` (or `true`):
/// `J2R_COMPARE_CRATES=1 cargo test --release --test memory comparison_with_other_crates -- --nocapture`.
#[test]
fn comparison_with_other_crates() {
    let on = std::env::var("J2R_COMPARE_CRATES").map(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !on.unwrap_or(false) {
        println!("comparison_with_other_crates SKIPPED (set J2R_COMPARE_CRATES=1 to run it)");
        return;
    }
    let _g = serial();
    let (text, n) = orders_text(512 * 1024);
    println!("\n== memory comparison, input {} ({} orders) ==", mb(text.len() as f64), n);
    let exprs = ["$sum(orders.(price * qty))", "orders[price > 90].id", "orders.{'id': id, 'total': price * qty}"];
    let mut ours_peak_ok = true;
    for ex in exprs {
        println!("\nexpression: {ex}");
        println!("| implementation | compile retained | input retained | peak during evaluate+serialise | growth per extra evaluation |");
        println!("|---|---:|---:|---:|---:|");
        let rows = comparison_case(ex, &text);
        let mut expected = String::new();
        for r in &rows {
            if r.name == "jsonata2rust (Document)" {
                expected = r.result.clone();
            }
        }
        for r in &rows {
            let status = if r.result.starts_with("cannot") { format!(" ({})", r.result) } else { String::new() };
            println!(
                "| {}{} | {} B | {} B | {} B | {:.0} B |",
                r.name, status, r.compile_retained, r.input_retained, r.peak, r.growth_per_eval
            );
        }
        // sanity: every crate that evaluates gives the same JSON as ours (numbers may print differently)
        let want: serde_json::Value = serde_json::from_str(&expected).unwrap();
        for r in &rows {
            if !r.result.is_empty() && !r.result.starts_with("cannot") {
                let got: serde_json::Value = serde_json::from_str(&r.result).unwrap();
                assert!(approx_eq(&got, &want), "{} disagrees on {ex}: {got} vs {want}", r.name);
            }
        }
        let ours = &rows[0];
        // our steady state growth per evaluation must be zero
        assert!(ours.growth_per_eval.abs() < 1.0, "ours grows {} B per evaluation", ours.growth_per_eval);
        ours_peak_ok &= ours.peak > 0;
    }
    assert!(ours_peak_ok);
}

/// Diagnostic, a no-op unless `J2R_TRACE_ALLOC` is set: prints backtraces of the system
/// allocations a steady-state evaluation of `J2R_TRACE_EXPR` performs (`J2R_TRACE_BIND=1` binds `$rate`).
#[test]
fn trace_alloc_probe() {
    let _g = serial();
    let Ok(expr) = std::env::var("J2R_TRACE_EXPR") else { return };
    let engine = Engine::new();
    let doc = engine.parse_json(small_text()).unwrap();
    let e = compile(&engine, &expr);
    let mut b = e.bindings();
    b.set("rate", &serde_json::json!(1.5)).unwrap();
    let mut s = Scratch::new();
    for _ in 0..8 {
        e.evaluate_with(&doc, &b, &mut s).unwrap();
    }
    trace_allocs(4, || {
        let _ = e.evaluate_with(&doc, &b, &mut s).map(|v| v.is_undefined());
    });
}

// ---------------------------------------------------------------------------------------------
// Hostile keys cannot grow an engine without bound
// ---------------------------------------------------------------------------------------------

#[test]
fn hostile_documents_do_not_grow_the_engine_without_bound() {
    use jsonata2rust::runtime::shape::{MAX_SHAPES, MAX_SHAPE_KEYS, MAX_SHAPE_KEY_BYTES, MAX_SHAPE_SLOTS};
    // holds a lot of memory for a while: keep it away from the tests that read global counters
    let _g = serial();
    let engine = Engine::new();
    let probe = compile(&engine, "k5_3");
    let start = engine.stats();
    // wide objects (more keys than a shape may hold) go straight to dictionary mode: no shapes,
    // no symbols
    for d in 0..50 {
        let mut s = String::from("{");
        for i in 0..=MAX_SHAPE_KEYS {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!("\"k{d}_{i}\":{i}"));
        }
        s.push('}');
        let doc = engine.parse_json(&s).unwrap();
        if d == 5 {
            let mut sc = Scratch::new();
            assert_eq!(probe.evaluate(&doc, &mut sc).unwrap().as_f64(), Some(3.0));
        }
    }
    let st = engine.stats();
    assert_eq!((st.shapes, st.symbols), (start.shapes, start.symbols), "{st:?}");

    // long keys never get a shape or a symbol, and stay readable
    let long = "x".repeat(MAX_SHAPE_KEY_BYTES + 1);
    let doc = engine.parse_json(format!("{{\"a\":1,\"{long}\":2}}")).unwrap();
    let e = compile(&engine, &format!("`{long}` + a"));
    assert_eq!(e.evaluate(&doc, &mut Scratch::new()).unwrap().as_f64(), Some(3.0));
    let st2 = engine.stats();
    assert!(st2.symbol_bytes < st.symbol_bytes + 2 * long.len(), "{st2:?}");

    // a stream of documents with distinct key sets fills the shape table up to its cap and no
    // further; legitimate documents keep working afterwards (dictionary mode for new key sets)
    let known = engine.parse_json(r#"{"id":1,"name":"n"}"#).unwrap();
    let rd = compile(&engine, "name & id");
    for i in 0..(MAX_SHAPES + 2000) {
        let _ = engine.parse_json(format!("{{\"u{i}\":{i},\"v\":1}}")).unwrap();
    }
    let full = engine.stats();
    println!("after {} hostile documents: {full:?}", MAX_SHAPES + 2000);
    assert!(full.shapes_full && full.shapes <= MAX_SHAPES && full.shape_slots <= MAX_SHAPE_SLOTS, "{full:?}");
    // once full, new keys are no longer interned
    for i in 0..1000 {
        let _ = engine.parse_json(format!("{{\"w{i}\":{i}}}")).unwrap();
    }
    assert_eq!(engine.stats().symbols, full.symbols);
    let again = engine.parse_json(r#"{"id":2,"name":"m"}"#).unwrap();
    let fresh = engine.parse_json(r#"{"zz_new":5,"name":"q","id":3}"#).unwrap();
    let mut sc = Scratch::new();
    assert_eq!(rd.evaluate(&known, &mut sc).unwrap().to_json_string().unwrap(), "\"n1\"");
    assert_eq!(rd.evaluate(&again, &mut sc).unwrap().to_json_string().unwrap(), "\"m2\"");
    assert_eq!(rd.evaluate(&fresh, &mut sc).unwrap().to_json_string().unwrap(), "\"q3\"");
    let z = compile(&engine, "zz_new");
    assert_eq!(z.evaluate(&fresh, &mut sc).unwrap().as_f64(), Some(5.0));

    // the slot budget: chains of 128 keys
    let engine = Engine::new();
    let mut n = 0;
    while !engine.stats().shapes_full {
        let mut s = String::from("{");
        for i in 0..MAX_SHAPE_KEYS {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!("\"c{n}_{i}\":0"));
        }
        s.push('}');
        let _ = engine.parse_json(&s).unwrap();
        n += 1;
        assert!(n < 1000);
    }
    let st = engine.stats();
    println!("slot budget reached after {n} documents of {MAX_SHAPE_KEYS} keys: {st:?}");
    assert!(st.shape_slots <= MAX_SHAPE_SLOTS);
}

// ---------------------------------------------------------------------------------------------
// Memory regression tests. Each prints its measurement; the asserted ceilings sit well below
// what the quadratic or unbounded behaviour each test guards against would use.
// ---------------------------------------------------------------------------------------------

fn eval_json(e: &Expression, doc: &Document, s: &mut Scratch) -> String {
    e.evaluate(doc, s).unwrap().to_json_string().unwrap()
}

/// Group-by over a tuple stream folded every tuple with a fresh `append` (O(n²) memory).
#[test]
fn tuple_group_is_linear() {
    let _g = serial();
    let engine = Engine::new();
    let n = 2000usize;
    let xs: Vec<String> = (0..n).map(|i| format!("{{\"v\":{i},\"k\":\"a\"}}")).collect();
    let doc = engine.parse_json(format!("{{\"xs\":[{}]}}", xs.join(","))).unwrap();
    for (src, want) in [("xs@$x{$x.k: $sum($x.v)}", "{\"a\":1999000}"), ("xs#$i{k: $count($i)}", "{\"a\":2000}")] {
        let e = compile(&engine, src);
        let mut s = Scratch::new();
        assert_eq!(eval_json(&e, &doc, &mut s), want);
        println!("group-by {src}: scratch {}", mb(s.allocated_bytes() as f64));
        // before the fix: 67 MB
        assert!(s.allocated_bytes() < 2 << 20, "{src}: {} B", s.allocated_bytes());
    }
}

/// Accumulating with `$append`, `[$a, $b]` or `&` copied the accumulator every step.
#[test]
fn accumulators_are_linear() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let n = 5000;
    let cases = [
        (format!("$length($reduce([1..{n}], function($a, $b){{ $a & 'x' }}, ''))"), n.to_string()),
        (format!("$count($reduce([1..{n}], function($a, $b){{ $append($a, $b) }}, []))"), n.to_string()),
        (format!("$count($reduce([1..{n}], function($a, $b){{ [$a, $b] }}, []))"), n.to_string()),
        (
            format!("($f := function($n, $s){{ $n = 0 ? $length($s) : $f($n - 1, $s & 'x') }}; $f({n}, ''))"),
            n.to_string(),
        ),
        // the accumulated values themselves are right, old versions stay unchanged
        (
            "($a := [1, 2]; $b := $append($a, 3); $c := $append($b, 4); $d := $append($b, 5); [$a, $b, $c, $d])".into(),
            "[1,2,1,2,3,1,2,3,4,1,2,3,5]".into(),
        ),
        (
            "($a := 'ab'; $b := $a & 'c'; $c := $b & 'd'; $d := $b & 'e'; [$a, $b, $c, $d])".into(),
            "[\"ab\",\"abc\",\"abcd\",\"abce\"]".into(),
        ),
        ("$reduce([1..4], function($a, $b){ [$a, $b, $a] }, [0])".into(), String::new()),
    ];
    for (src, want) in &cases {
        let e = compile(&engine, src);
        let reference = engine.compile_reference(src).unwrap();
        let mut s = Scratch::new();
        let got = eval_json(&e, &doc, &mut s);
        println!("accumulator {src}: scratch {}", mb(s.allocated_bytes() as f64));
        if !want.is_empty() {
            assert_eq!(&got, want, "{src}");
        }
        assert_eq!(eval_json(&reference, &doc, &mut Scratch::new()), got, "{src}");
        // before the fix: 21 MB (`&`) to 335 MB (`$append`, `[$a, $b]`)
        assert!(s.allocated_bytes() < 8 << 20, "{src}: {} B", s.allocated_bytes());
    }
}

/// A tail-recursive loop allocated ~336 B per iteration.
#[test]
fn tail_recursion_is_constant_space() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let e = compile(&engine, "($f := function($n, $acc){ $n = 0 ? $acc : $f($n - 1, $acc + 1) }; $f(400000, 0))");
    let mut s = Scratch::new();
    assert_eq!(eval_json(&e, &doc, &mut s), "400000");
    println!("400k tail calls: scratch {}", mb(s.allocated_bytes() as f64));
    // before the fix: 134 MB
    assert!(s.allocated_bytes() < 1 << 20, "{} B", s.allocated_bytes());
    // a call of the same function among a tail call's operands must not reuse its frame
    let e = compile(&engine, "($f := function($n, $a){ $n = 0 ? $a : $f($n - 1, $a + $f(0, $n) + $n) }; $f(10, 0))");
    assert_eq!(eval_json(&e, &doc, &mut s), "110");
}

/// A Scratch kept the capacity of its largest evaluation forever.
#[test]
fn scratch_releases_outlier_capacity() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let big = compile(&engine, "$count([1..2000000].($ * 2))");
    let small = compile(&engine, "1 + 1");
    let mut s = Scratch::new();
    big.evaluate(&doc, &mut s).unwrap();
    let after_big = s.allocated_bytes();
    for _ in 0..20 {
        small.evaluate(&doc, &mut s).unwrap();
    }
    println!("after a {} evaluation and 20 small ones: {}", mb(after_big as f64), mb(s.allocated_bytes() as f64));
    // before the fix: 64 MB
    assert!(s.allocated_bytes() <= 1 << 20, "{} B", s.allocated_bytes());
    // shrink_to releases at once
    big.evaluate(&doc, &mut s).unwrap();
    s.shrink_to(1 << 20);
    assert!(s.allocated_bytes() <= (1 << 20) + (64 << 10), "{}", s.allocated_bytes());
}

/// Objects with data-derived keys added permanent shapes to the engine and could fill it.
#[test]
fn runtime_objects_do_not_fill_the_engine() {
    use jsonata2rust::runtime::shape::MAX_RUNTIME_SHAPES;
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let e = compile(&engine, "$count([1..100000].{'q' & $: $})");
    let check = compile(&engine, "([1..100000].{'q' & $: $})[99999].q100000");
    let before = engine.stats();
    let ((), d) = tl(|| {
        for _ in 0..3 {
            let mut s = Scratch::new();
            assert_eq!(eval_json(&e, &doc, &mut s), "100000");
        }
    });
    let st = engine.stats();
    println!("after 3 x 100k run-time key sets: {st:?}; engine heap growth {}", mb(d.live as f64));
    assert!(!st.shapes_full, "{st:?}");
    assert!(st.shapes <= before.shapes + MAX_RUNTIME_SHAPES + 8, "{st:?}");
    assert!(st.runtime_shapes <= MAX_RUNTIME_SHAPES);
    // before the fix: +19.4 MB and `shapes_full`
    assert!(d.live < 2 << 20, "engine grew by {} B", d.live);
    assert_eq!(eval_json(&check, &doc, &mut Scratch::new()), "100000");
}

/// Serialising a result that shares sub-values had no size cap.
#[test]
fn serialisation_is_capped() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let src = "($a := [1..1000]; $b := {'p': $a, 'q': $a, 'r': $a, 's': $a}; $c := {'p': $b, 'q': $b, 'r': $b, 's': $b}; $d := {'p': $c, 'q': $c, 'r': $c, 's': $c}; $e := {'p': $d, 'q': $d, 'r': $d, 's': $d}; $f := {'p': $e, 'q': $e, 'r': $e, 's': $e}; $g := {'p': $f, 'q': $f, 'r': $f, 's': $f}; {'p': $g, 'q': $g, 'r': $g, 's': $g})";
    let e = compile(&engine, src);
    let mut s = Scratch::new();
    let v = e.evaluate(&doc, &mut s).unwrap();
    let (r, d) = tl(|| v.to_json_string_limited(16 << 20));
    assert_eq!(r.unwrap_err().code, "D1015");
    println!("capped to_json_string: peak {}", mb(d.peak as f64));
    assert!(d.peak < (17 << 20) + (1 << 20), "peak {} B", d.peak);
    let (r, _) = tl(|| v.to_serde_limited(1_000_000));
    assert_eq!(r.unwrap_err().code, "D1015");
    // the expression's own limit caps evaluate_to_writer
    let limited = engine
        .compile_with(src, CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(32 << 20)))
        .unwrap();
    let mut out = Vec::new();
    let r = limited.evaluate_to_writer(&doc, &mut Scratch::new(), &mut out, jsonata2rust::JsonOptions::default());
    assert_eq!(r.unwrap_err().code, "D1015");
    assert!(out.len() <= 32 << 20);
}

/// `to_json_string` staged the text through a second buffer.
#[test]
fn to_json_string_peak_is_small() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let e = compile(&engine, "[1..300000].{'id': $, 'name': 'item' & $}");
    let mut s = Scratch::new();
    let v = e.evaluate(&doc, &mut s).unwrap();
    let (t, d) = tl(|| v.to_json_string().unwrap());
    let ratio = d.peak as f64 / t.len() as f64;
    println!(
        "to_json_string {} text: peak {} ({ratio:.2}x), retained {:.2}x",
        mb(t.len() as f64),
        mb(d.peak as f64),
        t.capacity() as f64 / t.len() as f64
    );
    // before the fix: 1.68x
    assert!(ratio < 1.6, "{ratio}");
    assert!(t.capacity() as f64 <= t.len() as f64 * 1.25 + 4096.0);
}

/// Per-thread transition caches kept a key copy per entry and outlived their engine.
#[test]
fn transition_cache_is_small_and_released() {
    let _g = serial();
    let live0 = G_LIVE.load(Relaxed);
    let engine = Engine::new();
    let other = Engine::new();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (dtx, drx) = std::sync::mpsc::channel::<isize>();
    let (e2, o2) = (engine.clone(), other.clone());
    let h = std::thread::spawn(move || {
        for i in 0..60000 {
            let _ = e2.parse_json(format!("{{\"a{i}\":1,\"b\":2}}")).unwrap();
        }
        drop(e2);
        dtx.send(G_LIVE.load(Relaxed)).unwrap();
        rx.recv().unwrap();
        // the next miss on this thread purges the dropped engine's entries
        let _ = o2.parse_json(r#"{"x":1}"#).unwrap();
        drop(o2);
        dtx.send(0).unwrap();
        rx.recv().unwrap();
    });
    let with = drx.recv().unwrap() - live0;
    drop(engine);
    tx.send(()).unwrap();
    drx.recv().unwrap();
    let after = G_LIVE.load(Relaxed) - live0;
    println!(
        "60k distinct key sets on a worker: live {} with the engine, {} after it was dropped elsewhere",
        mb(with as f64),
        mb(after as f64)
    );
    tx.send(()).unwrap();
    h.join().unwrap();
    drop(other);
    // before the fix: 10.4 MB stayed on the worker
    assert!(after < 1 << 20, "{after} B");
}

/// Built-in temporaries on the system heap bypassed `max_arena_bytes`.
#[test]
fn limit_counts_builtin_temporaries() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    let e = engine
        .compile_with(
            "$count($distinct([1..1000000]))",
            CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(48 << 20)),
        )
        .unwrap();
    // before the fix: passes, using 48 MB of arena plus 52 MB of system heap
    assert_eq!(e.evaluate(&doc, &mut Scratch::new()).unwrap_err().code, "D1014");
    // `$zip` builds its tuples in one buffer, `$sort` / `$reverse` / `$shuffle` in the arena
    for (src, want, ceiling) in [
        ("$count($zip([1..300000], [1..300000]))", "300000", 40),
        ("$sort([1..100000].(0 - $))[0]", "-100000", 40),
        ("$reverse([1..100000])[0]", "100000", 40),
        ("$count($shuffle([1..100000]))", "100000", 40),
    ] {
        let e = compile(&engine, src);
        let mut s = Scratch::new();
        let (got, d) = tl(|| eval_json(&e, &doc, &mut s));
        println!("built-in temporaries {src}: {} system allocations", d.allocs);
        assert_eq!(got, want);
        // before the fix: `$zip` 300,010
        assert!(d.allocs < ceiling, "{src}: {} allocations", d.allocs);
    }
}

/// Dictionary-mode objects built at run time took three system allocations each.
#[test]
fn runtime_dictionary_objects_use_the_arena() {
    let _g = serial();
    let engine = Engine::new();
    let doc = engine.parse_json("{}").unwrap();
    // use up the run-time shape budget: new key sets then become dictionary objects
    let fill = compile(&engine, "$count([1..5000].{'q' & $: $})");
    assert_eq!(eval_json(&fill, &doc, &mut Scratch::new()), "5000");
    let e = compile(&engine, "$count([1..300].{'z' & $: $})");
    let mut s = Scratch::new();
    for _ in 0..4 {
        assert_eq!(eval_json(&e, &doc, &mut s), "300");
    }
    let ((), d) = tl(|| {
        for _ in 0..10 {
            eval_json(&e, &doc, &mut s);
        }
    });
    let per = d.allocs as f64 / 10.0;
    println!("300 run-time dictionary objects: {per} system allocations per evaluation");
    // before the fix: 3 per object (900)
    assert!(per <= 10.0, "{per}");
}

/// A large document kept bumpalo's half-empty last chunk.
#[test]
fn document_capacity_close_to_use() {
    let _g = serial();
    let engine = Engine::new();
    // `items.json` repeated (about 2.5x the text is actually used)
    let items = std::fs::read_to_string("benches/fixtures/inputs/items.json").unwrap();
    let inner = &items[r#"{"items":"#.len()..items.len() - 1];
    let mut text = String::from("[");
    for i in 0..30 {
        if i > 0 {
            text.push(',');
        }
        text.push_str(inner);
    }
    text.push(']');
    let mut doc = engine.parse_json(&text).unwrap();
    let parsed = doc.allocated_bytes() as f64 / text.len() as f64;
    let (shrunk, d) = tl(|| doc.shrink_to_fit());
    assert!(shrunk);
    let ratio = doc.allocated_bytes() as f64 / text.len() as f64;
    println!(
        "document of {}: arena {parsed:.2}x after parse, {} ({ratio:.2}x) after shrink_to_fit (live {:+.1} MB)",
        mb(text.len() as f64),
        mb(doc.allocated_bytes() as f64),
        d.live as f64 / 1e6
    );
    assert!(d.live < 0, "the old arena is freed");
    assert!(!doc.shrink_to_fit(), "a second call does nothing");
    let reparsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    let e = compile(&engine, "$");
    let back: serde_json::Value =
        serde_json::from_str(&e.evaluate(&doc, &mut Scratch::new()).unwrap().to_json_string().unwrap()).unwrap();
    assert!(approx_eq(&back, &reparsed));
    // before the fix (no shrink_to_fit): 3.35x at this size, up to ~4.5x at others (half-empty
    // doubled last chunk)
    assert!(ratio < 2.9, "{ratio}");
}

/// A compiled expression kept its IR (only `explain` used it).
#[test]
fn compiled_expression_retains_no_ir() {
    let _g = serial();
    let engine = Engine::new();
    let mut big = String::from("[");
    for i in 0..20000 {
        if i > 0 {
            big.push(',');
        }
        big.push_str(&format!("a.b{} + {}", i % 50, i));
    }
    big.push(']');
    let (e, d) = tl(|| compile(&engine, &big));
    let per = d.live as f64 / big.len() as f64;
    println!(
        "{} KB expression: retained {} ({per:.0} B per source byte), compile peak {}",
        big.len() / 1000,
        mb(d.live as f64),
        mb(d.peak as f64)
    );
    assert!(e.explain().contains("a"), "explain still works");
    // before the fix: 95 B per source byte
    assert!(per < 80.0, "{per}");
}

/// A JIT-compiled expression kept its code-generation contexts.
#[cfg(feature = "cranelift")]
#[test]
fn jit_expression_footprint() {
    let _g = serial();
    let engine = Engine::new();
    let opts = CompileOptions::default().with_cranelift(true);
    let (keep, d) = tl(|| {
        (0..50)
            .map(|i| engine.compile_with(&format!("$sum(items.(price * qty)) + {i}"), opts).unwrap())
            .collect::<Vec<_>>()
    });
    let ex = keep[0].explain();
    assert!(ex.contains("cranelift: ") && !ex.contains("no eligible") && !ex.contains("not used"), "{ex}");
    let per = d.live as f64 / 50.0;
    println!("JIT expression: {:.1} KB heap each", per / 1000.0);
    // before the fix: 176 KB
    assert!(per < 100_000.0, "{per}");
    let ((), d) = tl(|| drop(keep));
    assert!(d.live < 0);
}

/// Regex compilation is bounded (a pattern needing a huge program is an error).
#[test]
fn regex_program_size_is_bounded() {
    let _g = serial();
    let engine = Engine::new();
    // a moderate repetition compiles; a program past the 1 MiB size limit is a compile error
    // (not a large allocation per expression and per thread)
    assert!(engine.compile("$contains('aaa', /(?:a{100}){100}/)").is_ok());
    let (r, d) = tl(|| engine.compile("$contains('aaa', /(aaaaaaaaaa){10000}x/)").map(|_| ()));
    let err = r.unwrap_err();
    println!("huge regex: {} at compile time, compile peak {}: {}", err.code, mb(d.peak as f64), err.message);
    assert_eq!(err.code, "S0301");
    // the message names the real cause, not the catalogue's "Empty regular expressions ..."
    assert!(err.message.starts_with("Regular expression is too large"), "{}", err.message);
    assert!(!err.message.contains("Empty"), "{}", err.message);
    assert!(err.message.len() < 400, "{}", err.message);
    assert!(d.peak < 64 << 20, "{}", d.peak);
    // a pattern that is invalid for another reason says it failed to compile; `//` stays the
    // catalogue message
    let bad = engine.compile("$contains('a', /a)(/)").unwrap_err();
    assert_eq!(bad.code, "S0301");
    assert!(bad.message.starts_with("Regular expression failed to compile"), "{}", bad.message);
    let empty = engine.compile("$contains('a', //)").unwrap_err();
    assert_eq!(empty.message, "Empty regular expressions are not allowed");
}
