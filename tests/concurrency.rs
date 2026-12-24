//! Thread-safety requirements of `docs/thread-safety.md`: one test per case of its matrix
//! (`tsNN_...`). Complements the stress tests of `tests/threads.rs`.
//!
//! Every multi-threaded test runs under a watchdog (`guarded`): a deadlock fails the test with a
//! message instead of hanging the run. Threads start at barriers, threads blocked inside a native
//! are detected through a `Gate`, and waits use timeouts only to detect a hang (`time_bound`,
//! scaled by 10 in debug builds and by `J2R_TEST_TIME_SCALE`). Cases that need the `cranelift`
//! feature are in the `jit` module at the end. `J2R_SCALING=1` enables the informational scaling
//! test (ts55).
#![allow(clippy::needless_update, clippy::type_complexity)]

#[macro_use]
mod concurrency_util;
#[path = "corpus/differential.rs"]
mod corpus;

use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Barrier, OnceLock};
use std::time::{Duration, Instant};

use concurrency_util::*;
use jsonata2rust::api::{Arena, Ctx, Symbol};
use jsonata2rust::error::{JsonataError, Result};
use jsonata2rust::{
    Bindings, CompileOptions, Document, Engine, EngineStats, Expression, JsonOptions, Limits, NativeFn, Scratch, Value,
};
use serde_json::json;

#[global_allocator]
static ALLOC: Counting = Counting;

// ---------------------------------------------------------------------------------------------
// fixtures
// ---------------------------------------------------------------------------------------------

/// Orders with nested objects and arrays; `variant` changes the key order of the order objects
/// (another shape) without changing what the expressions below compute.
fn orders_json(n: usize, variant: usize) -> String {
    let mut items = Vec::new();
    for i in 0..n {
        let price = (i % 13) as f64 + 0.5;
        let qty = (i % 5) + 1;
        let o = match variant % 3 {
            0 => format!(
                r#"{{"id":{i},"customer":"c{}","price":{price},"qty":{qty},"tags":["a","b","t{}"],"ship":{{"city":"city{}","zip":{}}}}}"#,
                i % 7,
                i % 3,
                i % 4,
                10000 + i
            ),
            1 => format!(
                r#"{{"qty":{qty},"price":{price},"id":{i},"ship":{{"zip":{},"city":"city{}"}},"customer":"c{}","tags":["a","b","t{}"]}}"#,
                10000 + i,
                i % 4,
                i % 7,
                i % 3
            ),
            _ => format!(
                r#"{{"extra{variant}":true,"id":{i},"customer":"c{}","tags":["a","b","t{}"],"price":{price},"ship":{{"city":"city{}","zip":{}}},"qty":{qty}}}"#,
                i % 7,
                i % 3,
                i % 4,
                10000 + i
            ),
        };
        items.push(o);
    }
    format!(r#"{{"orders":[{}],"name":"Shop \u00e9\u4e2d"}}"#, items.join(","))
}

/// Expressions over `orders_json` documents (paths, predicates, group-by, sort, higher-order
/// functions, recursion, string functions, object construction).
const MIX: &[&str] = &[
    "$sum(orders.(price * qty))",
    "orders[price > 6].customer",
    "$count(orders[qty >= 3])",
    "orders{customer: $sum(price)}",
    "$map(orders, function($o){ $o.id * 2 })[[0..4]]",
    "orders^(>price, id)[0].id",
    "$join(orders.ship.city, ',')",
    "$uppercase(name) & ' ' & $string($count(orders))",
    "orders.tags[0]",
    "$reduce(orders.qty, function($a, $b){ $a + $b })",
    "$distinct(orders.ship.city)",
    "orders.{'id': id, 'z': ship.zip}[id = 3]",
    "$sort(orders.price)[-1]",
    "$filter(orders, function($o){ $o.qty = 2 }).id",
    "($f := function($n){ $n <= 1 ? 1 : $n * $f($n - 1) }; $f(10))",
    "$string(orders[0]) & $string($keys(orders[1]))",
];

fn golden_all(e: &[Expression], d: &Document) -> Vec<String> {
    let mut s = Scratch::new();
    e.iter().map(|x| ev(x, d, &mut s)).collect()
}

fn compile_all(engine: &Engine, src: &[&str]) -> Vec<Expression> {
    src.iter().map(|s| engine.compile(s).unwrap()).collect()
}

fn as_json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|_| json!(s))
}

/// Every number as an 64 (`json!` keeps integers and floats apart).
fn norm(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Number(n) => json!(n.as_f64().unwrap()),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(norm).collect()),
        serde_json::Value::Object(o) => serde_json::Value::Object(o.into_iter().map(|(k, v)| (k, norm(v))).collect()),
        other => other,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A native that returns its first argument, or panics (on purpose, quietly) when it is "boom".
fn boom<'x>(_ctx: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    let v = a.first().copied().unwrap_or(Value::Undefined);
    if v.as_str() == Some("boom") {
        panic!("{PANIC_MARK}: boom");
    }
    Ok(v)
}

// ---------------------------------------------------------------------------------------------
// ts01, ts02: auto traits
// ---------------------------------------------------------------------------------------------

fn assert_send_sync<T: Send + Sync + ?Sized>() {}
fn assert_send<T: Send>() {}

#[test]
fn ts01_public_types_are_send_and_sync() {
    assert_send_sync::<Engine>();
    assert_send_sync::<Expression>();
    assert_send_sync::<Document>();
    assert_send_sync::<Bindings>();
    assert_send_sync::<Value<'static>>();
    assert_send_sync::<JsonataError>();
    assert_send_sync::<EngineStats>();
    assert_send_sync::<Limits>();
    assert_send_sync::<CompileOptions>();
    assert_send_sync::<NativeFn>();
    assert_send_sync::<Symbol>();
    assert_send_sync::<JsonOptions>();
    assert_send::<Scratch>();
    assert_send::<Arena>();
}

// The calls below are ambiguous (a compile error) exactly when the type implements the trait.
trait AmbiguousIfSync<A> {
    fn check() {}
}
impl<T: ?Sized> AmbiguousIfSync<()> for T {}
impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
trait AmbiguousIfSend<A> {
    fn check() {}
}
impl<T: ?Sized> AmbiguousIfSend<()> for T {}
impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

#[test]
fn ts02_scratch_arena_ctx_are_not_shareable() {
    <Scratch as AmbiguousIfSync<_>>::check();
    <Arena as AmbiguousIfSync<_>>::check();
    <Ctx<'static> as AmbiguousIfSync<_>>::check();
    <Ctx<'static> as AmbiguousIfSend<_>>::check();
    // the compile-fail doc tests on `Scratch` and `Ctx` show the rejected programs
}

// ---------------------------------------------------------------------------------------------
// ts03 - ts06: concurrent compile
// ---------------------------------------------------------------------------------------------

/// The corpus expressions that compile, with their golden results over the corpus inputs
/// (`evaluate_json`; compiled on a separate engine).
fn corpus_golden() -> &'static (Vec<&'static str>, Vec<Vec<String>>) {
    static G: OnceLock<(Vec<&'static str>, Vec<Vec<String>>)> = OnceLock::new();
    G.get_or_init(|| {
        let engine = Engine::new();
        let mut srcs = Vec::new();
        let mut gold = Vec::new();
        for s in corpus::EXPRS {
            let Ok(e) = engine.compile(s) else { continue };
            srcs.push(*s);
            gold.push(corpus::INPUTS.iter().map(|i| run_json(&e, i)).collect());
        }
        (srcs, gold)
    })
}

fn run_json(e: &Expression, input: &str) -> String {
    match e.evaluate_json(input) {
        Ok(s) => s,
        Err(err) => format!("ERR {}", err.code),
    }
}

#[test]
#[cfg_attr(miri, ignore = "the whole corpus is too slow under Miri")]
fn ts03_concurrent_compile_of_different_sources() {
    guarded(120, || {
        let (srcs, gold) = corpus_golden();
        let engine = Engine::new();
        let barrier = Barrier::new(THREADS);
        let compiled: Vec<Vec<(usize, Expression)>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..THREADS)
                .map(|t| {
                    let (engine, barrier) = (&engine, &barrier);
                    sc.spawn(move || {
                        barrier.wait();
                        let mine: Vec<(usize, Expression)> = (t..srcs.len())
                            .step_by(THREADS)
                            .map(|i| (i, engine.compile(srcs[i]).expect(srcs[i])))
                            .collect();
                        for (i, e) in &mine {
                            for (k, inp) in corpus::INPUTS.iter().enumerate() {
                                assert_eq!(run_json(e, inp), gold[*i][k], "expr `{}` input {inp}", srcs[*i]);
                            }
                        }
                        mine
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        // the plans equal those of a compile on its own (same engine, afterwards)
        let mut n = 0;
        for (i, e) in compiled.iter().flatten() {
            let alone = engine.compile(srcs[*i]).unwrap();
            assert_eq!(e.explain(), alone.explain(), "{}", srcs[*i]);
            n += 1;
        }
        assert_eq!(n, srcs.len());
    });
}

/// Sources with field names, object constructors (shapes at compile time), regex literals,
/// lambdas and `$eval`.
const SAME_SOURCES: &[&str] = &[
    "a.b.c",
    "items[price > 5].name",
    "{\"x\": a, \"y\": b, \"z\": {\"p\": 1, \"q\": [1,2]}}",
    "items.{\"n\": name, \"t\": price * qty, \"c\": cat}",
    "$sum(items.price)",
    "$count(items[cat = \"x\"])",
    "items{cat: $sum(price)}",
    "$map(items, function($i){ $i.price * $i.qty })",
    "$filter(items, function($i){ $i.qty > 1 }).name",
    "$sort(items, function($l, $r){ $l.price > $r.price }).name",
    "$replace(\"abcabc\", /b+/, \"-\")",
    "$match(\"x1y22\", /\\d+/).match",
    "$split(\"a,b;c\", /[,;]/)",
    "$eval(\"1 + 2\")",
    "($x := 3; $y := function($a){ $a * $x }; $y(4))",
    "items^(price).name",
    "$string(items[0])",
    "$keys(items[0])",
    "{\"k1\": 1, \"k2\": 2, \"k3\": 3, \"k4\": 4}.k3",
    "fresh_name_1.fresh_name_2[fresh_name_3 = 1]",
    "a.**.c",
    "$distinct(items.cat)",
    "$join(items.name, \"|\")",
    "$reduce(items.qty, function($a, $b){ $a + $b }, 0)",
    "$exists(items[0].missing_field)",
    "items[0].(price + qty)",
    "$average(items.price)",
    "$max(items.price) - $min(items.price)",
    "$lookup(items[0], \"name\")",
    "$merge([{\"m1\": 1}, {\"m2\": 2}])",
    "$spread(items[0])",
    "$each(items[0], function($v, $k){ $k })",
    "$formatNumber(1234.5, \"#,##0.00\")",
    "$fromMillis(0, \"[Y0001]-[M01]-[D01]\")",
    "$uppercase(items[0].name) & $lowercase(\"ABC\")",
    "$substring(\"hello world\", 3, 5)",
    "items.price ~> $sum()",
    "($f := function($n){ $n <= 1 ? 1 : $n * $f($n - 1) }; $f(8))",
    "$zip([1,2],[3,4])",
    "$type(items)",
];

const SAME_INPUT: &str = r#"{"a":{"b":{"c":7}},"b":2,"items":[{"name":"a","price":10,"qty":2,"cat":"x"},{"name":"b","price":55,"qty":1,"cat":"y"},{"name":"c","price":7.5,"qty":4,"cat":"x"}]}"#;

#[test]
fn ts04_concurrent_compile_of_identical_sources() {
    guarded(120, || {
        // a fresh engine that compiles every source once
        let alone = Engine::new();
        let alone_exprs = compile_all(&alone, SAME_SOURCES);
        let want_stats = alone.stats();
        let adoc = alone.parse_json(SAME_INPUT).unwrap();
        let gold = golden_all(&alone_exprs, &adoc);

        let engine = Engine::new();
        let rounds = iters(5);
        let barrier = Barrier::new(THREADS);
        let all: Vec<Vec<Expression>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..THREADS)
                .map(|t| {
                    let (engine, barrier) = (&engine, &barrier);
                    sc.spawn(move || {
                        let mut out = Vec::new();
                        for _ in 0..rounds {
                            barrier.wait();
                            for k in 0..SAME_SOURCES.len() {
                                let i = (k + t * 5) % SAME_SOURCES.len();
                                out.push((i, engine.compile(SAME_SOURCES[i]).unwrap()));
                            }
                        }
                        out.sort_by_key(|(i, _)| *i);
                        out.into_iter().map(|(_, e)| e).collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        // counted before anything is evaluated (evaluation may intern and create shapes too)
        let got = engine.stats();
        assert_eq!(got.symbols, want_stats.symbols, "symbols: concurrent {got:?} alone {want_stats:?}");
        assert_eq!(got.shapes, want_stats.shapes, "shapes: concurrent {got:?} alone {want_stats:?}");
        let doc = engine.parse_json(SAME_INPUT).unwrap();
        let mut s = Scratch::new();
        for exprs in &all {
            assert_eq!(exprs.len(), SAME_SOURCES.len() * rounds);
            for (j, e) in exprs.iter().enumerate() {
                let i = j / rounds;
                assert_eq!(ev(e, &doc, &mut s), gold[i], "{}", SAME_SOURCES[i]);
            }
        }
    });
}

const BAD_SOURCES: &[&str] = &[
    "(",
    "a.",
    "$f(",
    "[1, 2",
    "{\"a\": }",
    "1 +",
    "a[",
    "function($x){",
    "\"unterminated",
    "`unterminated",
    "/[/",
    "a ~> ",
    "$x := ",
    "1 2",
    "items[price > 5",
    "$sum(1, 2",
    "{\"a\": 1, }",
    "?",
    "a:=1",
    "($f := function($a, $a){ $a }; $f(1, 2))",
];

#[test]
fn ts05_concurrent_compile_errors_are_deterministic() {
    guarded(60, || {
        let outcome = |engine: &Engine, src: &str, doc: &Document, s: &mut Scratch| -> String {
            match engine.compile(src) {
                Ok(e) => format!("ok {}", ev(&e, doc, s)),
                Err(e) => format!("err {} at {}", e.code, e.position),
            }
        };
        let srcs: Vec<&str> = BAD_SOURCES.iter().chain(SAME_SOURCES.iter()).copied().collect();
        let alone = Engine::new();
        let adoc = alone.parse_json(SAME_INPUT).unwrap();
        let mut s = Scratch::new();
        let gold: Vec<String> = srcs.iter().map(|x| outcome(&alone, x, &adoc, &mut s)).collect();
        assert!(gold.iter().filter(|g| g.starts_with("err")).count() >= 15, "{gold:?}");
        let engine = Engine::new();
        let doc = engine.parse_json(SAME_INPUT).unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, doc, barrier, srcs, gold) = (&engine, &doc, &barrier, &srcs, &gold);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(10) {
                        for k in 0..srcs.len() {
                            let i = (k * 7 + t + r) % srcs.len();
                            assert_eq!(outcome(engine, srcs[i], doc, &mut s), gold[i], "{}", srcs[i]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
fn ts06_compile_while_other_threads_evaluate() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(orders_json(40, 0)).unwrap();
        let exprs = compile_all(&engine, MIX);
        let gold = golden_all(&exprs, &doc);
        let barrier = Barrier::new(THREADS);
        let rounds = iters(60);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, doc, exprs, gold, barrier) = (&engine, &doc, &exprs, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    if t % 2 == 0 {
                        // compilers: new field names and constant-key objects every round
                        for r in 0..rounds {
                            let src = format!(
                                "{{\"k_{t}_{r}\": f_{t}_{r}, \"c_{t}_{r}\": $sum(g_{t}_{r}.h), \"o\": orders[0].id}}"
                            );
                            let e = engine.compile(&src).unwrap();
                            let d = engine
                                .parse_json(format!(
                                    r#"{{"f_{t}_{r}":{r},"g_{t}_{r}":[{{"h":1}},{{"h":{t}}}],"orders":[{{"id":5}}]}}"#
                                ))
                                .unwrap();
                            let want = format!(r#"{{"k_{t}_{r}":{r},"c_{t}_{r}":{},"o":5}}"#, 1 + t);
                            assert_eq!(ev(&e, &d, &mut s), want);
                        }
                    } else {
                        for r in 0..rounds {
                            for k in 0..exprs.len() {
                                let i = (k + t + r) % exprs.len();
                                assert_eq!(ev(&exprs[i], doc, &mut s), gold[i], "{}", MIX[i]);
                            }
                        }
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts07, ts08: different expressions
// ---------------------------------------------------------------------------------------------

#[test]
fn ts07_different_expressions_shared_document() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(orders_json(50, 0)).unwrap();
        let exprs = compile_all(&engine, MIX);
        let gold = golden_all(&exprs, &doc);
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (doc, exprs, gold, barrier) = (&doc, &exprs, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    let mine: Vec<usize> = (t..exprs.len()).step_by(THREADS).collect();
                    barrier.wait();
                    for _ in 0..iters(300) {
                        for &i in &mine {
                            assert_eq!(ev(&exprs[i], doc, &mut s), gold[i], "{}", MIX[i]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
fn ts08_different_expressions_own_documents() {
    guarded(120, || {
        let engine = Engine::new();
        let exprs = compile_all(&engine, MIX);
        let texts: Vec<String> = (0..THREADS).map(|t| orders_json(20 + t, t)).collect();
        // golden values per thread document, computed alone
        let gold: Vec<Vec<String>> =
            texts.iter().map(|tx| golden_all(&exprs, &engine.parse_json(tx).unwrap())).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, exprs, gold, barrier, text) = (&engine, &exprs, &gold, &barrier, &texts[t]);
                sc.spawn(move || {
                    barrier.wait();
                    let doc = engine.parse_json(text).unwrap();
                    let mut s = Scratch::new();
                    for r in 0..iters(150) {
                        let i = (t + r) % exprs.len();
                        let j = (i + 5) % exprs.len();
                        assert_eq!(ev(&exprs[i], &doc, &mut s), gold[t][i], "{}", MIX[i]);
                        assert_eq!(ev(&exprs[j], &doc, &mut s), gold[t][j], "{}", MIX[j]);
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts09 - ts14: the same expression
// ---------------------------------------------------------------------------------------------

const ONE_EXPR: &str = "{\"total\": $sum(orders.(price * qty)), \"by\": orders{customer: $count($)}, \
     \"top\": (orders^(>price, id))[[0..2]].id, \"cities\": $distinct(orders.ship.city), \
     \"m\": $map(orders[qty > 3], function($o){ $o.id & '-' & $o.customer })}";

#[test]
fn ts09_same_expression_many_threads_shared_document() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(orders_json(60, 0)).unwrap();
        let e = engine.compile(ONE_EXPR).unwrap();
        let gold = ev(&e, &doc, &mut Scratch::new());
        assert!(gold.starts_with("{\"total\""), "{gold}");
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for _ in 0..THREADS {
                let (e, doc, gold, barrier) = (&e, &doc, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(500) {
                        assert_eq!(&ev(e, doc, &mut s), gold);
                    }
                });
            }
        });
    });
}

#[test]
fn ts10_same_expression_documents_of_different_shapes() {
    guarded(120, || {
        let engine = Engine::new();
        let mut texts: Vec<String> = (0..6).map(|v| orders_json(15 + v, v)).collect();
        // a dictionary-mode order (more than 128 keys) among ordinary ones
        let wide: String = (0..140).map(|k| format!("\"w{k}\":{k},")).collect();
        texts.push(format!(
            r#"{{"orders":[{{{wide}"id":1,"customer":"c1","price":3.5,"qty":4,"tags":["x"],"ship":{{"city":"cityW","zip":1}}}},{{"id":2,"customer":"c2","price":9,"qty":1,"tags":[],"ship":{{"city":"cityV","zip":2}}}}],"name":"wide"}}"#
        ));
        let docs: Vec<Document> = texts.iter().map(|t| engine.parse_json(t).unwrap()).collect();
        let e = engine.compile(ONE_EXPR).unwrap();
        let mut s = Scratch::new();
        let gold: Vec<String> = docs.iter().map(|d| ev(&e, d, &mut s)).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, docs, gold, barrier) = (&e, &docs, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(400) {
                        let k = (r + t) % docs.len();
                        assert_eq!(ev(e, &docs[k], &mut s), gold[k], "document {k}");
                    }
                });
            }
        });
    });
}

fn add1<'x>(_c: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(Value::Number(a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) + 1.0))
}
fn times2<'x>(_c: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(Value::Number(a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) * 2.0))
}
static ADD1: NativeFn = NativeFn { name: "add1", min_args: 1, max_args: 1, call: add1 };
static TIMES2: NativeFn = NativeFn { name: "times2", min_args: 1, max_args: 1, call: times2 };

#[test]
fn ts11_same_expression_own_bindings_per_thread() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"v": 10}"#).unwrap();
        let e = engine
            .compile("{\"id\": $id, \"scaled\": v * $rate, \"f\": $fn(v), \"e\": $eval('$id'), \"o\": $obj.k}")
            .unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, doc, barrier) = (&e, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(400) {
                        let id = (t * 100_000 + r) as f64;
                        let mut b = Bindings::new();
                        b.set("id", &json!(id)).unwrap();
                        b.set("$rate", &json!(t as f64 + 0.5)).unwrap();
                        b.set("obj", &json!({"k": format!("t{t}")})).unwrap();
                        b.set_function("fn", if t % 2 == 0 { &ADD1 } else { &TIMES2 });
                        let f = if t % 2 == 0 { 11.0 } else { 20.0 };
                        let want =
                            json!({"id": id, "scaled": 10.0 * (t as f64 + 0.5), "f": f, "e": id, "o": format!("t{t}")});
                        assert_eq!(norm(as_json(&ev_with(e, doc, &b, &mut s))), norm(want));
                    }
                });
            }
        });
    });
}

#[test]
fn ts12_same_expression_shared_bindings_different_documents() {
    guarded(120, || {
        let engine = Engine::new();
        let e = engine.compile("v * $rate + $obj.k").unwrap();
        let mut b = Bindings::new();
        b.set("rate", &json!(2.5)).unwrap();
        b.set("obj", &json!({"k": 1})).unwrap();
        let docs: Vec<Document> =
            (0..THREADS).map(|t| engine.parse_json(format!(r#"{{"v": {t}}}"#)).unwrap()).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, b, docs, barrier) = (&e, &b, &docs, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(500) {
                        let k = (t + r) % docs.len();
                        assert_eq!(e.evaluate_with(&docs[k], b, &mut s).unwrap().as_f64(), Some(k as f64 * 2.5 + 1.0));
                    }
                });
            }
        });
    });
}

#[test]
fn ts13_every_evaluate_entry_point_concurrently() {
    guarded(120, || {
        let engine = Engine::new();
        let text = orders_json(30, 0);
        let doc = engine.parse_json(&text).unwrap();
        let js: serde_json::Value = serde_json::from_str(&text).unwrap();
        let e = engine
            .compile("{\"names\": orders[price > 8].customer, \"t\": $sum(orders.qty), \"z\": orders[0].ship}")
            .unwrap();
        let b = Bindings::new();
        let want = as_json(&ev(&e, &doc, &mut Scratch::new()));
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, b, doc, js, text, want, barrier) = (&e, &b, &doc, &js, &text, &want, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(140) {
                        let got = match (t + r) % 7 {
                            0 => ev(e, doc, &mut s),
                            1 => ev_with(e, doc, b, &mut s),
                            2 => e.evaluate_with_opt(Some(doc), b, &mut s).unwrap().unwrap().to_json_string().unwrap(),
                            3 => ev_serde(e, js, &mut s),
                            4 => e
                                .evaluate_serde_with_opt(Some(js), b, &mut s)
                                .unwrap()
                                .unwrap()
                                .to_json_string()
                                .unwrap(),
                            5 => {
                                let mut out = Vec::new();
                                assert!(e.evaluate_to_writer(doc, &mut s, &mut out, JsonOptions::default()).unwrap());
                                String::from_utf8(out).unwrap()
                            }
                            _ => e.evaluate_json(text).unwrap(),
                        };
                        assert_eq!(&as_json(&got), want, "entry point {}", (t + r) % 7);
                    }
                });
            }
        });
    });
}

#[test]
fn ts14_scratch_handed_round_a_ring_of_threads() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(orders_json(30, 0)).unwrap();
        let exprs = compile_all(&engine, MIX);
        let gold = golden_all(&exprs, &doc);
        let n = THREADS;
        let laps = iters(20);
        let hops = n * laps;
        let (txs, rxs): (Vec<_>, Vec<_>) = (0..n).map(|_| mpsc::channel::<(usize, usize, Scratch)>()).unzip();
        let (done_tx, done_rx) = mpsc::channel::<(usize, usize)>();
        for (i, tx) in txs.iter().enumerate() {
            tx.send((i, 0, Scratch::new())).unwrap();
        }
        std::thread::scope(|sc| {
            for (t, rx) in rxs.into_iter().enumerate() {
                let next = txs[(t + 1) % n].clone();
                let done = done_tx.clone();
                let (doc, exprs, gold) = (&doc, &exprs, &gold);
                sc.spawn(move || {
                    // every scratch visits every thread `laps` times
                    for _ in 0..n * laps {
                        let (id, h, mut s) = rx.recv_timeout(time_bound(60)).expect("ring stalled");
                        let i = (id + h) % exprs.len();
                        assert_eq!(ev(&exprs[i], doc, &mut s), gold[i], "{}", MIX[i]);
                        if h + 1 == hops {
                            done.send((id, h + 1)).unwrap();
                        } else {
                            next.send((id, h + 1, s)).unwrap();
                        }
                    }
                });
            }
        });
        drop(done_tx);
        let mut finished: Vec<(usize, usize)> = done_rx.iter().collect();
        finished.sort();
        assert_eq!(finished, (0..n).map(|i| (i, hops)).collect::<Vec<_>>());
    });
}

// ---------------------------------------------------------------------------------------------
// ts15 - ts17: shared input and shared results
// ---------------------------------------------------------------------------------------------

#[test]
fn ts15_shared_document_and_arc_document_dropped_by_last_worker() {
    guarded(120, || {
        let engine = Engine::new();
        let exprs = Arc::new(compile_all(&engine, MIX));
        let text = orders_json(40, 1);
        let doc = Arc::new(engine.parse_json(&text).unwrap());
        let gold = Arc::new(golden_all(&exprs, &doc));
        let weak = Arc::downgrade(&doc);
        let shared = engine.parse_json(&text).unwrap();
        let barrier = Arc::new(Barrier::new(THREADS + 1));
        let hs: Vec<_> = (0..THREADS)
            .map(|t| {
                let (exprs, doc, gold, barrier) = (exprs.clone(), doc.clone(), gold.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait(); // the main thread has dropped its handle
                    let mut s = Scratch::new();
                    for r in 0..iters(200) {
                        let i = (t + r) % exprs.len();
                        assert_eq!(ev(&exprs[i], &doc, &mut s), gold[i]);
                    }
                })
            })
            .collect();
        drop(doc);
        barrier.wait();
        // meanwhile the main thread reads a shared `&Document` too
        std::thread::scope(|sc| {
            for t in 0..2 {
                let (exprs, gold, shared) = (&exprs, &gold, &shared);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    for r in 0..iters(200) {
                        let i = (t * 3 + r) % exprs.len();
                        assert_eq!(&ev(&exprs[i], shared, &mut s), &gold[i]);
                    }
                });
            }
        });
        for h in hs {
            h.join().unwrap();
        }
        assert!(weak.upgrade().is_none(), "the last worker dropped the document");
    });
}

#[test]
fn ts16_foreign_serde_value_while_ingesting_the_same_text() {
    guarded(120, || {
        let engine = Engine::new();
        let text = orders_json(40, 2);
        let js: serde_json::Value = serde_json::from_str(&text).unwrap();
        let exprs = compile_all(&engine, MIX);
        let gold: Vec<serde_json::Value> =
            golden_all(&exprs, &engine.parse_json(&text).unwrap()).iter().map(|g| as_json(g)).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, exprs, gold, js, text, barrier) = (&engine, &exprs, &gold, &js, &text, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(80) {
                        let i = (t + r) % exprs.len();
                        let got = if t % 2 == 0 {
                            ev_serde(&exprs[i], js, &mut s)
                        } else {
                            let d = engine.parse_json(text).unwrap();
                            ev(&exprs[i], &d, &mut s)
                        };
                        // key order of foreign objects is the caller map's: compare as JSON values
                        assert_eq!(as_json(&got), gold[i], "{}", MIX[i]);
                    }
                });
            }
        });
    });
}

#[test]
fn ts17_result_value_read_by_several_threads() {
    guarded(60, || {
        let engine = Engine::new();
        let text = orders_json(30, 0);
        let js: serde_json::Value = serde_json::from_str(&text).unwrap();
        let e = engine
            .compile("{\"names\": orders.customer, \"u\": $uppercase(name), \"first\": orders[0], \"s\": name}")
            .unwrap();
        let mut s = Scratch::new();
        for _ in 0..iters(20) {
            // strings of foreign input carry a lazily computed ASCII flag: the threads race on it
            let v = e.evaluate_serde(&js, &mut s).unwrap();
            let outs: Vec<(String, serde_json::Value, String)> = std::thread::scope(|sc| {
                let hs: Vec<_> = (0..4)
                    .map(|_| {
                        let v = &v;
                        sc.spawn(move || {
                            (v.to_json_string().unwrap(), v.to_serde().unwrap(), serde_json::to_string(v).unwrap())
                        })
                    })
                    .collect();
                hs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let want = v.to_json_string().unwrap();
            for (a, b, c) in outs {
                assert_eq!(a, want);
                assert_eq!(b, as_json(&want));
                assert_eq!(as_json(&c), as_json(&want));
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// ts18, ts19: determinism over the differential corpus
// ---------------------------------------------------------------------------------------------

struct Corpus {
    srcs: Vec<&'static str>,
    exprs: Vec<Expression>,
    refs: Vec<Expression>,
    docs: Vec<Document>,
    jsons: Vec<serde_json::Value>,
    gold_doc: Vec<Vec<String>>,
    gold_serde: Vec<Vec<String>>,
}

fn corpus_setup(engine: &Engine) -> Corpus {
    let mut c = Corpus {
        srcs: Vec::new(),
        exprs: Vec::new(),
        refs: Vec::new(),
        docs: corpus::INPUTS.iter().map(|i| engine.parse_json(i).unwrap()).collect(),
        jsons: corpus::INPUTS.iter().map(|i| serde_json::from_str(i).unwrap()).collect(),
        gold_doc: Vec::new(),
        gold_serde: Vec::new(),
    };
    let mut s = Scratch::new();
    for src in corpus::EXPRS {
        let (Ok(e), Ok(r)) = (engine.compile(src), engine.compile_reference(src)) else { continue };
        c.gold_doc.push(c.docs.iter().map(|d| ev(&e, d, &mut s)).collect());
        c.gold_serde.push(c.jsons.iter().map(|j| ev_serde(&e, j, &mut s)).collect());
        c.srcs.push(src);
        c.exprs.push(e);
        c.refs.push(r);
    }
    c
}

#[test]
#[cfg_attr(miri, ignore = "the whole corpus is too slow under Miri")]
fn ts18_corpus_results_equal_single_threaded_results() {
    guarded(300, || {
        let engine = Engine::new();
        let c = corpus_setup(&engine);
        let pairs = c.exprs.len() * c.docs.len();
        assert!(pairs > 2000, "{pairs}");
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (c, barrier) = (&c, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    let start = t * pairs / THREADS;
                    for k in 0..pairs {
                        let p = (start + k) % pairs;
                        let (x, i) = (p / c.docs.len(), p % c.docs.len());
                        let e = &c.exprs[x];
                        assert_eq!(ev(e, &c.docs[i], &mut s), c.gold_doc[x][i], "`{}` input {i}", c.srcs[x]);
                        assert_eq!(
                            ev_serde(e, &c.jsons[i], &mut s),
                            c.gold_serde[x][i],
                            "`{}` serde input {i}",
                            c.srcs[x]
                        );
                    }
                });
            }
        });
    });
}

#[test]
#[cfg_attr(miri, ignore = "the whole corpus is too slow under Miri")]
fn ts19_corpus_reference_and_specialised_compilers_concurrently() {
    guarded(300, || {
        let engine = Engine::new();
        let c = corpus_setup(&engine);
        let pairs = c.exprs.len() * c.docs.len();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (c, barrier) = (&c, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    let start = (t * 7919) % pairs;
                    for k in 0..pairs {
                        let p = (start + k) % pairs;
                        let (x, i) = (p / c.docs.len(), p % c.docs.len());
                        // half the threads run the reference compiler's code, half the specialised
                        let e = if t % 2 == 0 { &c.refs[x] } else { &c.exprs[x] };
                        assert_eq!(
                            ev(e, &c.docs[i], &mut s),
                            c.gold_doc[x][i],
                            "`{}` input {i} (thread {t})",
                            c.srcs[x]
                        );
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts20 - ts26: built-ins with state
// ---------------------------------------------------------------------------------------------

#[test]
fn ts20_eval_under_concurrency() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"a": 1, "b": 2}"#).unwrap();
        let shared = engine.compile("$eval('a + b')").unwrap();
        let own = engine.compile("$eval('a + ' & $string($n))").unwrap();
        let nested = engine.compile("$eval('$eval(\"a + 1\") + 1')").unwrap();
        let ident = engine.compile("$eval('$id') & ':' & $eval('$string(b)')").unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (doc, shared, own, nested, ident, barrier) = (&doc, &shared, &own, &nested, &ident, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    // 300 distinct texts per thread: more than the cache holds, evicted by others
                    for r in 0..iters(300) {
                        let n = (t * 1_000_000 + r) as f64;
                        let mut b = Bindings::new();
                        b.set("n", &json!(n)).unwrap();
                        b.set("id", &json!(format!("t{t}r{r}"))).unwrap();
                        assert_eq!(shared.evaluate(doc, &mut s).unwrap().as_f64(), Some(3.0));
                        assert_eq!(own.evaluate_with(doc, &b, &mut s).unwrap().as_f64(), Some(1.0 + n));
                        assert_eq!(nested.evaluate(doc, &mut s).unwrap().as_f64(), Some(3.0));
                        assert_eq!(
                            ident.evaluate_with(doc, &b, &mut s).unwrap().as_str(),
                            Some(format!("t{t}r{r}:2").as_str())
                        );
                    }
                });
            }
        });
    });
}

fn one<'x>(_c: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(Value::Number(1.0))
}
fn two<'x>(_c: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(Value::Number(2.0))
}

#[test]
fn ts21_eval_cache_and_register_function_under_concurrency() {
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("f", "", one).unwrap();
        let doc = engine.parse_json("{}").unwrap();
        let via_eval = engine.compile("$eval('$f()')").unwrap();
        let direct = engine.compile("$f()").unwrap();
        let registered = AtomicBool::new(false);
        let start = Barrier::new(THREADS);
        let end = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, doc, via_eval, direct, registered, start, end) =
                    (&engine, &doc, &via_eval, &direct, &registered, &start, &end);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    start.wait();
                    if t == 0 {
                        engine.register_function("f", "", two).unwrap();
                        registered.store(true, SeqCst);
                    } else {
                        let mut after = 0;
                        let mut spins = 0usize;
                        while after < iters(50) {
                            let was = registered.load(SeqCst);
                            let v = via_eval.evaluate(doc, &mut s).unwrap().as_f64().unwrap();
                            if was {
                                assert_eq!(v, 2.0, "an `$eval` after the registration must see the new function");
                                after += 1;
                            } else {
                                assert!(v == 1.0 || v == 2.0, "{v}");
                            }
                            // compiled before the registration: keeps the function it resolved
                            assert_eq!(direct.evaluate(doc, &mut s).unwrap().as_f64(), Some(1.0));
                            spins += 1;
                            assert!(spins < 10_000_000, "the registration never became visible");
                        }
                        let fresh = engine.compile("$f()").unwrap();
                        assert_eq!(fresh.evaluate(doc, &mut s).unwrap().as_f64(), Some(2.0));
                    }
                    end.wait();
                });
            }
        });
    });
}

const REGEX_EXPR: &str = "{\
     \"m\": $match(s, /([a-z]+)(\\d+)/).groups, \
     \"r\": $replace(s, /([a-z])(\\d)/, function($m){ $uppercase($m.groups[0]) & '<' & $m.groups[1] & '>' }), \
     \"sp\": $split(s, /[,;]/), \
     \"c\": $contains(s, /x\\d/), \
     \"lb\": $replace(s, /(?<=a)b/, 'B'), \
     \"bk\": $match(s, /(.)\\1/).match, \
     \"str\": $replace(s, 'a', '_')}";

#[test]
fn ts22_regex_builtins_under_concurrency() {
    guarded(120, || {
        let engine = Engine::new();
        let e = engine.compile(REGEX_EXPR).unwrap();
        let inputs: Vec<String> =
            (0..12).map(|k| format!("ab{k}x{k};aab,cc{} dd{}abb;x9 zz{}", k * 7, k + 1, k % 3)).collect();
        let docs: Vec<Document> =
            inputs.iter().map(|s| engine.parse_json(json!({ "s": s }).to_string()).unwrap()).collect();
        let mut sc0 = Scratch::new();
        let gold: Vec<String> = docs.iter().map(|d| ev(&e, d, &mut sc0)).collect();
        assert!(gold.iter().all(|g| g.starts_with('{')), "{gold:?}");
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, docs, gold, barrier) = (&e, &docs, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(300) {
                        let k = (r * 5 + t) % docs.len();
                        assert_eq!(ev(e, &docs[k], &mut s), gold[k], "input {k}");
                    }
                });
            }
        });
    });
}

const PICTURES: &[&str] = &[
    "[Y0001]-[M01]-[D01]",
    "[D01]/[M01]/[Y0001]",
    "[H01]:[m01]:[s01]",
    "[Y0001]-[M01]-[D01]T[H01]:[m01]:[s01].[f001]",
    "[M01]/[D01]/[Y0001] [h]:[m01] [P]",
    "[Y]-[d]",
    "[D1o] [MNn] [Y]",
    "[FNn], [D1] [MNn,3-3] [Y0001]",
    "[Y0001][M01][D01][H01][m01]",
    "[H01]h[m01]",
    "[Y0001]-W[W01]",
    "[D01].[M01].[Y01]",
];
const ZONES: &[&str] = &["+0000", "-0500", "+0530"];

#[test]
fn ts23_date_time_pictures_under_concurrency() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e = engine
            .compile("[$fromMillis($ms, $p), $fromMillis($ms, $p, $tz), $toMillis($fromMillis($ms, $p), $p)]")
            .unwrap();
        let rounds = iters(48);
        let case = |pi: usize, k: usize| {
            let mut b = Bindings::new();
            b.set("ms", &json!(1_000_000_000_000i64 + k as i64 * 86_400_123)).unwrap();
            b.set("p", &json!(PICTURES[pi])).unwrap();
            b.set("tz", &json!(ZONES[k % ZONES.len()])).unwrap();
            b
        };
        let mut s0 = Scratch::new();
        let gold: Vec<Vec<String>> = (0..PICTURES.len())
            .map(|pi| (0..rounds).map(|k| ev_with(&e, &doc, &case(pi, k), &mut s0)).collect())
            .collect();
        assert!(gold.iter().flatten().filter(|g| g.starts_with('[')).count() > rounds * 6, "{gold:?}");
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, doc, gold, barrier, case) = (&e, &doc, &gold, &barrier, &case);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for k in 0..rounds {
                        // every thread cycles through all 12 pictures (8 are cached per thread)
                        for j in 0..PICTURES.len() {
                            let pi = (j + t) % PICTURES.len();
                            assert_eq!(ev_with(e, doc, &case(pi, k), &mut s), gold[pi][k], "picture {}", PICTURES[pi]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
fn ts24_clock_is_per_evaluation() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e = engine
            .compile("($a := $map([1..2000], function($i){ $millis() }); {\"n\": $count($distinct($a)), \"v\": $a[0], \"now\": $toMillis($now()), \"m\": $millis()})")
            .unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for _ in 0..THREADS {
                let (e, doc, barrier) = (&e, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(60) {
                        let before = now_ms();
                        let r = as_json(&ev(e, doc, &mut s));
                        let after = now_ms();
                        let v = r["v"].as_i64().unwrap();
                        assert_eq!(r["n"], json!(1), "one clock value per evaluation: {r}");
                        assert_eq!(r["now"].as_i64(), Some(v), "{r}");
                        assert_eq!(r["m"].as_i64(), Some(v), "{r}");
                        assert!(before <= v && v <= after, "{before} <= {v} <= {after}");
                    }
                });
            }
        });
    });
}

#[test]
fn ts25_random_streams_are_per_evaluation() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e = engine
            .compile("($r := [1..1000].$random(); {\"min\": $min($r), \"max\": $max($r), \"n\": $count($distinct($r)), \"first\": $r[0], \"sh\": $shuffle([1..50])})")
            .unwrap();
        let barrier = Barrier::new(THREADS);
        let firsts: Vec<Vec<u64>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..THREADS)
                .map(|_| {
                    let (e, doc, barrier) = (&e, &doc, &barrier);
                    sc.spawn(move || {
                        let mut s = Scratch::new();
                        let mut firsts = Vec::new();
                        barrier.wait();
                        for _ in 0..iters(100) {
                            let r = as_json(&ev(e, doc, &mut s));
                            let (lo, hi) = (r["min"].as_f64().unwrap(), r["max"].as_f64().unwrap());
                            assert!((0.0..1.0).contains(&lo) && (0.0..1.0).contains(&hi), "{r}");
                            assert_eq!(r["n"], json!(1000), "a value repeated within one evaluation");
                            let mut sh: Vec<i64> =
                                r["sh"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
                            sh.sort();
                            assert_eq!(sh, (1..=50).collect::<Vec<_>>());
                            firsts.push(r["first"].as_f64().unwrap().to_bits());
                        }
                        firsts
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let all: Vec<u64> = firsts.into_iter().flatten().collect();
        let distinct: HashSet<u64> = all.iter().copied().collect();
        assert_eq!(distinct.len(), all.len(), "two evaluations drew the same stream");
    });
}

#[test]
fn ts26_bindings_and_variables_never_leak_between_evaluations() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e =
            engine.compile("{\"s\": $secret, \"e\": $eval('$secret'), \"x\": ($x := $secret; $x), \"y\": $y}").unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, doc, barrier) = (&e, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(300) {
                        let mut b = Bindings::new();
                        if t % 2 == 0 {
                            let v = format!("t{t}-{r}");
                            b.set("secret", &json!(v)).unwrap();
                            assert_eq!(as_json(&ev_with(e, doc, &b, &mut s)), json!({"s": v, "e": v, "x": v}));
                        } else {
                            // unbound here, while other threads bind it at the same moment
                            assert_eq!(ev_with(e, doc, &b, &mut s), "{}");
                            assert_eq!(ev(e, doc, &mut s), "{}");
                        }
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts27 - ts33: limits are per evaluation and per thread
// ---------------------------------------------------------------------------------------------

const LOOP: &str = "($f := function($n){ $f($n + 1) }; $f(0))";
const LONG_WALK: &str =
    "($a := [1..20000].{\"k\": $, \"v\": [$, $ * 2]}; $b := [1..20000].{\"k\": $, \"v\": [$, $ * 2]}; \
     [$a = $b, $count($a.**), $length($string($a)), $sum($a.v)])";

fn with_limits(l: Limits) -> CompileOptions {
    CompileOptions::default().with_limits(l)
}

#[test]
fn ts27_timeout_on_one_thread_does_not_cut_others_short() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let limited = engine.compile_with(LOOP, with_limits(Limits::new().with_timeout_ms(50))).unwrap();
        let walk = engine.compile(LONG_WALK).unwrap();
        let gold = ev(&walk, &doc, &mut Scratch::new());
        assert!(gold.starts_with("[true,"), "{gold}");
        let done = AtomicBool::new(false);
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            let (limited, doc, done, barrier) = (&limited, &doc, &done, &barrier);
            sc.spawn(move || {
                let mut s = Scratch::new();
                barrier.wait();
                for _ in 0..iters(6) {
                    assert_eq!(ev(limited, doc, &mut s), "ERR D1012");
                }
                done.store(true, SeqCst);
            });
            for _ in 0..3 {
                let (walk, gold) = (&walk, &gold);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    let mut n = 0;
                    while !done.load(SeqCst) || n < 2 {
                        assert_eq!(&ev(walk, doc, &mut s), gold);
                        n += 1;
                    }
                });
            }
        });
    });
}

#[test]
fn ts28_same_expression_timeout_is_measured_per_evaluation() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e = engine
            .compile_with(
                "($f := function($i){ $i >= $n ? $i : $f($i + 1) }; $f(0))",
                with_limits(Limits::new().with_timeout_ms(200)),
            )
            .unwrap();
        let done = AtomicBool::new(false);
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            let (e, doc, done, barrier) = (&e, &doc, &done, &barrier);
            sc.spawn(move || {
                let mut s = Scratch::new();
                let mut b = Bindings::new();
                b.set("n", &json!(1e15)).unwrap();
                barrier.wait();
                for _ in 0..iters(3) {
                    assert_eq!(ev_with(e, doc, &b, &mut s), "ERR D1012");
                }
                done.store(true, SeqCst);
            });
            for t in 0..3 {
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    let mut n = 0usize;
                    while !done.load(SeqCst) || n < 2 {
                        let k = 50 + (n + t) % 50;
                        let mut b = Bindings::new();
                        b.set("n", &json!(k)).unwrap();
                        assert_eq!(ev_with(e, doc, &b, &mut s), k.to_string());
                        n += 1;
                    }
                });
            }
        });
    });
}

#[test]
fn ts29_arena_limit_is_per_evaluation() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let src = "$count([1..100000].{\"k\": $, \"s\": $string($)})";
        let limited = engine.compile_with(src, with_limits(Limits::new().with_max_arena_bytes(1 << 20))).unwrap();
        let free = engine.compile(src).unwrap();
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            for t in 0..4 {
                let (limited, free, doc, barrier) = (&limited, &free, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(5) {
                        if t % 2 == 0 {
                            assert_eq!(ev(limited, doc, &mut s), "ERR D1014");
                        } else {
                            assert_eq!(ev(free, doc, &mut s), "100000");
                        }
                    }
                });
            }
        });
    });
}

const NON_TAIL: &str = "($f := function($n){ $n = 0 ? 0 : 1 + $f($n - 1) }; $f(depth))";

#[test]
fn ts30_depth_limit_is_per_evaluation() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"depth": 500}"#).unwrap();
        let limited = engine.compile_with(NON_TAIL, with_limits(Limits::new().with_max_depth(50))).unwrap();
        let free = engine.compile(NON_TAIL).unwrap();
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            for t in 0..4 {
                let (limited, free, doc, barrier) = (&limited, &free, &doc, &barrier);
                // non-tail recursion needs stack: give the threads plenty
                std::thread::Builder::new()
                    .stack_size(64 << 20)
                    .spawn_scoped(sc, move || {
                        let mut s = Scratch::new();
                        barrier.wait();
                        for _ in 0..iters(20) {
                            if t % 2 == 0 {
                                assert_eq!(ev(limited, doc, &mut s), "ERR D1011");
                            } else {
                                assert_eq!(ev(free, doc, &mut s), "500");
                            }
                        }
                    })
                    .unwrap();
            }
        });
    });
}

#[test]
#[cfg_attr(miri, ignore = "deep recursion is too slow under Miri")]
fn ts31_stack_guard_uses_the_evaluating_threads_stack() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"depth": 1500}"#).unwrap();
        let e = engine.compile(NON_TAIL).unwrap();
        let barrier = Barrier::new(3);
        std::thread::scope(|sc| {
            for (t, stack) in [(0, 1usize << 20), (1, 256 << 20), (2, 256 << 20)] {
                let (e, doc, barrier) = (&e, &doc, &barrier);
                std::thread::Builder::new()
                    .stack_size(stack)
                    .spawn_scoped(sc, move || {
                        let mut s = Scratch::new();
                        barrier.wait();
                        for _ in 0..iters(10) {
                            let want = if t == 0 { "ERR D1011" } else { "1500" };
                            assert_eq!(ev(e, doc, &mut s), want, "thread with {stack} bytes of stack");
                        }
                    })
                    .unwrap();
            }
        });
    });
}

const DEEP_PAIR: &str = "($a := $reduce([1..100000], function($acc, $x){ [[$acc]] }, 0); \
     $b := $reduce([1..100000], function($acc, $x){ [[$acc]] }, 0); $a = $b)";
const SMALL_WALKS: &str = "($a := [[[[1, {\"k\": [2]}]]]]; $b := [[[[1, {\"k\": [2]}]]]]; \
     [$a = $b, $string($a), $count($distinct([$a, $b])), $count($a.**)])";

#[test]
#[cfg_attr(miri, ignore = "100,000-deep values are too slow under Miri")]
fn ts32_stack_trip_record_is_per_thread() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let deep = engine.compile(DEEP_PAIR).unwrap();
        let small = engine.compile(SMALL_WALKS).unwrap();
        let gold = ev(&small, &doc, &mut Scratch::new());
        assert!(gold.starts_with("[true,"), "{gold}");
        let done = AtomicBool::new(false);
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            let (deep, doc, done, barrier) = (&deep, &doc, &done, &barrier);
            std::thread::Builder::new()
                .stack_size(4 << 20)
                .spawn_scoped(sc, move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(4) {
                        assert_eq!(ev(deep, doc, &mut s), "ERR D1011");
                    }
                    done.store(true, SeqCst);
                })
                .unwrap();
            for _ in 0..3 {
                let (small, gold) = (&small, &gold);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    let mut n = 0;
                    while !done.load(SeqCst) || n < 10 {
                        assert_eq!(&ev(small, doc, &mut s), gold);
                        n += 1;
                    }
                });
            }
        });
    });
}

#[test]
#[cfg_attr(miri, ignore = "deadline and deep values are too slow under Miri")]
fn ts33_per_thread_state_is_restored_after_panics_and_limits() {
    quiet_test_panics();
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("boom", "", boom).unwrap();
        let doc = engine.parse_json(r#"{"x": "boom"}"#).unwrap();
        let walk = engine.compile(LONG_WALK).unwrap();
        let small = engine.compile(SMALL_WALKS).unwrap();
        let (walk_gold, small_gold) = (ev(&walk, &doc, &mut Scratch::new()), ev(&small, &doc, &mut Scratch::new()));
        let wait_past = |t0: Instant, ms: u64| {
            while t0.elapsed() < Duration::from_millis(ms) {
                std::thread::yield_now();
            }
        };
        let mut s = Scratch::new();
        // 1. a native panics inside an evaluation that has a 30 ms deadline
        let panicking =
            engine.compile_with("[$boom(x), $count([1..10])]", with_limits(Limits::new().with_timeout_ms(30))).unwrap();
        let t0 = Instant::now();
        assert!(catch_unwind(AssertUnwindSafe(|| panicking.evaluate(&doc, &mut s).map(|_| ()))).is_err());
        wait_past(t0, 60);
        // the deadline is over: an unlimited walk on this thread must not see it
        assert_eq!(ev(&walk, &doc, &mut s), walk_gold, "after a panic under a deadline");
        // 2. a walker stopped by a deadline (D1012), then an unlimited walk
        let timed = engine.compile_with(LONG_WALK, with_limits(Limits::new().with_timeout_ms(1))).unwrap();
        assert_eq!(ev(&timed, &doc, &mut s), "ERR D1012");
        assert_eq!(ev(&walk, &doc, &mut s), walk_gold, "after a deadline hit");
        // 3. a stack trip (D1011) and a panic after it, then small walks
        let deep = engine.compile(DEEP_PAIR).unwrap();
        assert_eq!(ev(&deep, &doc, &mut s), "ERR D1011");
        assert_eq!(ev(&small, &doc, &mut s), small_gold, "after a stack trip");
        let boom_after_trip = engine.compile(&format!("[{DEEP_PAIR}, $boom(x)]")).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| boom_after_trip.evaluate(&doc, &mut s).map(|_| ()))).is_err());
        assert_eq!(ev(&small, &doc, &mut s), small_gold, "after a panic following a stack trip");
        assert_eq!(ev(&walk, &doc, &mut s), walk_gold);
    });
}

// ---------------------------------------------------------------------------------------------
// ts34 - ts37: error isolation
// ---------------------------------------------------------------------------------------------

fn odd_fails<'x>(_c: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    let n = a.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
    if n as i64 % 2 == 1 {
        Err(JsonataError::custom("X0001", 0, "odd argument").boxed())
    } else {
        Ok(Value::Number(n / 2.0))
    }
}

#[test]
fn ts34_native_errors_stay_with_their_evaluation() {
    guarded(60, || {
        let engine = Engine::new();
        engine.register_function("half", "<n:n>", odd_fails).unwrap();
        let e = engine.compile("$half(n) + 1").unwrap();
        let docs: Vec<Document> =
            (0..THREADS).map(|t| engine.parse_json(format!(r#"{{"n": {}}}"#, t * 2 + t % 2)).unwrap()).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for (t, doc) in docs.iter().enumerate() {
                let (e, barrier) = (&e, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(500) {
                        let want = if t % 2 == 1 { "ERR X0001".to_string() } else { (t + 1).to_string() };
                        assert_eq!(ev(e, doc, &mut s), want);
                    }
                });
            }
        });
    });
}

fn after_panic_checks(engine: &Engine, tag: &str) {
    let mut s = Scratch::new();
    let doc = engine.parse_json(r#"{"a": [1, 2, 3], "s": "a-b-c"}"#).unwrap();
    let e = engine
        .compile(&format!("{{\"sum\": $sum(a), \"t\": \"{tag}\", \"r\": $replace(s, /-/, '+'), \"e\": $eval('a[1]')}}"))
        .unwrap();
    assert_eq!(as_json(&ev(&e, &doc, &mut s)), json!({"sum": 6, "t": tag, "r": "a+b+c", "e": 2}));
    let name = format!("late_{tag}");
    engine.register_function(&name, "", one).unwrap();
    assert_eq!(ev(&engine.compile(&format!("${name}()")).unwrap(), &doc, &mut s), "1");
}

#[test]
fn ts35_native_panic_reaches_only_its_caller() {
    quiet_test_panics();
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("boom", "", boom).unwrap();
        let e = engine.compile("$boom(x) & '-' & $string($count(items))").unwrap();
        let bad = engine.parse_json(r#"{"x": "boom", "items": [1, 2]}"#).unwrap();
        let good = engine.parse_json(r#"{"x": "ok", "items": [1, 2, 3]}"#).unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, e, bad, good, barrier) = (&engine, &e, &bad, &good, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(30) {
                        if t % 2 == 0 {
                            let r = catch_unwind(AssertUnwindSafe(|| e.evaluate(bad, &mut s).map(|_| ())));
                            let p = r.expect_err("the native's panic reaches its caller");
                            let msg = p.downcast_ref::<String>().cloned().unwrap_or_default();
                            assert!(msg.contains(PANIC_MARK), "{msg}");
                        }
                        // the same scratch keeps working, on every thread
                        assert_eq!(ev(e, good, &mut s), "\"ok-3\"");
                    }
                    barrier.wait();
                    after_panic_checks(engine, &format!("t{t}"));
                });
            }
        });
    });
}

#[test]
fn ts36_native_panic_inside_eval_regex_callback_and_sort() {
    quiet_test_panics();
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("boom", "", boom).unwrap();
        let exprs = compile_all(
            &engine,
            &[
                "$eval('$boom(x)')",
                "$replace('a-b-c', /-/, function($m){ $boom(x) })",
                "$sort([3, 1, 2], function($a, $b){ $boom(x) = 'z' })",
                "$map([1, 2], function($v){ $boom(x) & $string($v) })",
            ],
        );
        let bad = engine.parse_json(r#"{"x": "boom"}"#).unwrap();
        let good = engine.parse_json(r#"{"x": "ok"}"#).unwrap();
        let gold = golden_all(&exprs, &good);
        assert_eq!(gold[1], "\"aokbokc\"");
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            for t in 0..4 {
                let (engine, exprs, bad, good, gold, barrier) = (&engine, &exprs, &bad, &good, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(20) {
                        let i = (t + r) % exprs.len();
                        if t % 2 == 0 {
                            assert!(
                                catch_unwind(AssertUnwindSafe(|| exprs[i].evaluate(bad, &mut s).map(|_| ()))).is_err()
                            );
                        }
                        for (k, x) in exprs.iter().enumerate() {
                            assert_eq!(ev(x, good, &mut s), gold[k]);
                        }
                    }
                    barrier.wait();
                    after_panic_checks(engine, &format!("u{t}"));
                });
            }
        });
    });
}

#[test]
fn ts37_documents_of_another_engine_fail_alone() {
    guarded(60, || {
        let (e1, e2) = (Engine::new(), Engine::new());
        let text = orders_json(10, 0);
        let (d1, d2) = (e1.parse_json(&text).unwrap(), e2.parse_json(&text).unwrap());
        let exprs = compile_all(&e1, MIX);
        let gold = golden_all(&exprs, &d1);
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (exprs, gold, d1, d2, barrier) = (&exprs, &gold, &d1, &d2, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(100) {
                        let i = (t + r) % exprs.len();
                        if t % 2 == 0 {
                            assert_eq!(ev(&exprs[i], d2, &mut s), "ERR D1040");
                        }
                        assert_eq!(ev(&exprs[i], d1, &mut s), gold[i]);
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts38, ts39: engines are independent
// ---------------------------------------------------------------------------------------------

#[test]
fn ts38_two_engines_on_two_thread_groups() {
    guarded(60, || {
        let engines = [Engine::new(), Engine::new()];
        engines[0].register_function("f", "", one).unwrap();
        engines[1].register_function("f", "", two).unwrap();
        // phase 1: only engine 0 is used; engine 1's tables must not move
        let before = engines[1].stats();
        let barrier = Barrier::new(THREADS);
        let work = |engine: &Engine, g: usize, t: usize, rounds: usize| {
            let mut s = Scratch::new();
            for r in 0..rounds {
                let d = engine.parse_json(format!(r#"{{"k{g}_{t}_{r}": {r}, "common": 1}}"#)).unwrap();
                let e = engine.compile(&format!("$f() * 100 + k{g}_{t}_{r} + common")).unwrap();
                assert_eq!(e.evaluate(&d, &mut s).unwrap().as_f64(), Some(((g + 1) * 100 + r + 1) as f64));
            }
        };
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engines, barrier, work) = (&engines, &barrier, &work);
                sc.spawn(move || {
                    barrier.wait();
                    work(&engines[0], 0, t, iters(40));
                });
            }
        });
        assert_eq!(engines[1].stats(), before, "engine 1 changed while only engine 0 was used");
        // phase 2: both at once
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engines, barrier, work) = (&engines, &barrier, &work);
                sc.spawn(move || {
                    barrier.wait();
                    work(&engines[t % 2], t % 2, t + 100, iters(40));
                });
            }
        });
    });
}

#[test]
fn ts39_more_engines_than_the_per_thread_cache_holds() {
    guarded(60, || {
        let engines: Vec<Engine> = (0..6).map(|_| Engine::new()).collect();
        let exprs: Vec<Expression> = engines
            .iter()
            .map(|e| e.compile("$sum(orders.(price * qty)) & ':' & orders[0].ship.city").unwrap())
            .collect();
        let texts: Vec<String> = (0..6).map(|k| orders_json(5 + k, k)).collect();
        let gold: Vec<String> =
            (0..6).map(|k| ev(&exprs[k], &engines[k].parse_json(&texts[k]).unwrap(), &mut Scratch::new())).collect();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engines, exprs, texts, gold, barrier) = (&engines, &exprs, &texts, &gold, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(120) {
                        let k = (r + t) % engines.len();
                        let d = engines[k].parse_json(&texts[k]).unwrap();
                        assert_eq!(ev(&exprs[k], &d, &mut s), gold[k], "engine {k}");
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts40 - ts42: drop while others evaluate
// ---------------------------------------------------------------------------------------------

#[test]
fn ts40_drop_expressions_and_engine_clones_while_others_evaluate() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = Arc::new(engine.parse_json(orders_json(30, 0)).unwrap());
        let keep = Arc::new(compile_all(&engine, MIX));
        let gold = Arc::new(golden_all(&keep, &doc));
        let mut victims: Vec<Expression> = (0..40).map(|k| engine.compile(MIX[k % MIX.len()]).unwrap()).collect();
        let clones: Vec<Engine> = (0..8).map(|_| engine.clone()).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let hs: Vec<_> = (0..THREADS)
            .map(|t| {
                let (keep, gold, doc, stop, ready) =
                    (keep.clone(), gold.clone(), doc.clone(), stop.clone(), ready_tx.clone());
                std::thread::spawn(move || {
                    let mut s = Scratch::new();
                    let mut n = 0usize;
                    while !stop.load(SeqCst) || n < 50 {
                        let i = (t + n) % keep.len();
                        assert_eq!(ev(&keep[i], &doc, &mut s), gold[i], "{}", MIX[i]);
                        if n == 0 {
                            ready.send(()).unwrap();
                        }
                        n += 1;
                    }
                })
            })
            .collect();
        for _ in 0..THREADS {
            ready_rx.recv_timeout(time_bound(30)).expect("evaluator started");
        }
        // every evaluator is running: drop expressions one by one, then the engine handles
        let mut s = Scratch::new();
        while let Some(e) = victims.pop() {
            let _ = ev(&e, &doc, &mut s);
            drop(e);
        }
        drop(clones);
        drop(engine);
        stop.store(true, SeqCst);
        for h in hs {
            h.join().unwrap();
        }
    });
}

#[test]
fn ts41_last_arc_of_an_expression_dropped_on_a_worker() {
    guarded(60, || {
        let engine = Engine::new();
        let doc = Arc::new(engine.parse_json(orders_json(20, 0)).unwrap());
        let e = Arc::new(engine.compile(ONE_EXPR).unwrap());
        let gold = Arc::new(ev(&e, &doc, &mut Scratch::new()));
        let weak = Arc::downgrade(&e);
        let barrier = Arc::new(Barrier::new(THREADS + 1));
        let hs: Vec<_> = (0..THREADS)
            .map(|_| {
                let (e, doc, gold, barrier) = (e.clone(), doc.clone(), gold.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let mut s = Scratch::new();
                    for _ in 0..iters(100) {
                        assert_eq!(&ev(&e, &doc, &mut s), &*gold);
                    }
                })
            })
            .collect();
        drop(e);
        drop(engine);
        barrier.wait();
        for h in hs {
            h.join().unwrap();
        }
        assert!(weak.upgrade().is_none(), "the last worker dropped the expression");
    });
}

#[test]
fn ts42_whole_engines_dropped_while_others_ingest() {
    guarded(120, || {
        let done = AtomicBool::new(false);
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            let (done, barrier) = (&done, &barrier);
            sc.spawn(move || {
                barrier.wait();
                for r in 0..iters(50) {
                    // a whole engine: created, used and dropped on this thread
                    let engine = Engine::new();
                    let d = engine.parse_json(format!(r#"{{"tmp_{r}": [{{"a": 1}}, {{"a": {r}}}]}}"#)).unwrap();
                    let e = engine.compile(&format!("$sum(tmp_{r}.a)")).unwrap();
                    assert_eq!(e.evaluate(&d, &mut Scratch::new()).unwrap().as_f64(), Some(1.0 + r as f64));
                    drop((e, d, engine));
                }
                done.store(true, SeqCst);
            });
            for t in 1..THREADS {
                sc.spawn(move || {
                    let engine = Engine::new();
                    let e = engine.compile("$sum(*.v) + $count($keys($))").unwrap();
                    let mut s = Scratch::new();
                    barrier.wait();
                    let mut n = 0usize;
                    while !done.load(SeqCst) || n < 20 {
                        // a new key every time: the per-thread transition cache misses and inserts
                        let d = engine.parse_json(format!(r#"{{"x{t}_{n}": {{"v": {n}}}, "y": {{"v": 1}}}}"#)).unwrap();
                        assert_eq!(e.evaluate(&d, &mut s).unwrap().as_f64(), Some(n as f64 + 1.0 + 2.0));
                        n += 1;
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------------------------
// ts43 - ts45: the shape table under concurrent ingest
// ---------------------------------------------------------------------------------------------

const KEYS: [&str; 12] = ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9", "k10", "k11"];

/// The `j`-th key set: a subset of `KEYS` of 3 to 7 keys in a permuted order.
fn key_set(j: usize) -> Vec<usize> {
    let n = 3 + j % 5;
    let mut v: Vec<usize> = (0..KEYS.len()).collect();
    // a deterministic shuffle driven by `j`
    let mut x = (j as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    v.truncate(n);
    v
}

fn key_set_doc(t: usize, d: usize) -> String {
    let objs: Vec<String> = (0..30)
        .map(|o| {
            let ks = key_set(t * 40 + d * 7 + o);
            let fields: Vec<String> = ks.iter().map(|&k| format!("\"{}\":{}", KEYS[k], k * 10 + o)).collect();
            format!("{{{}}}", fields.join(","))
        })
        .collect();
    format!("[{}]", objs.join(","))
}

const KEY_EXPRS: &[&str] = &["$.[k0, k5, k11]", "$sum($.k3)", "$count($[k1 > 50])", "$.$keys($)[0]"];

#[test]
fn ts43_concurrent_ingest_of_many_key_sets() {
    guarded(120, || {
        let docs_per_thread = iters(25);
        let texts: Vec<Vec<String>> =
            (0..THREADS).map(|t| (0..docs_per_thread).map(|d| key_set_doc(t, d)).collect()).collect();
        // alone: a fresh engine that compiles the expressions, then ingests every text
        let alone = Engine::new();
        let aexprs = compile_all(&alone, KEY_EXPRS);
        let gold: Vec<Vec<Vec<String>>> = texts
            .iter()
            .map(|ts| ts.iter().map(|tx| golden_all(&aexprs, &alone.parse_json(tx).unwrap())).collect())
            .collect();
        let want = alone.stats();
        let engine = Engine::new();
        let exprs = compile_all(&engine, KEY_EXPRS);
        let barrier = Barrier::new(THREADS);
        let docs: Vec<Vec<Document>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..THREADS)
                .map(|t| {
                    let (engine, texts, barrier) = (&engine, &texts, &barrier);
                    sc.spawn(move || {
                        barrier.wait();
                        texts[t].iter().map(|tx| engine.parse_json(tx).unwrap()).collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let got = engine.stats();
        assert_eq!((got.shapes, got.symbols), (want.shapes, want.symbols), "concurrent {got:?} alone {want:?}");
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (exprs, docs, texts, gold) = (&exprs, &docs, &texts, &gold);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    for (d, doc) in docs[t].iter().enumerate() {
                        assert_eq!(doc.root().to_json_string().unwrap(), texts[t][d], "round trip");
                        for (k, e) in exprs.iter().enumerate() {
                            assert_eq!(ev(e, doc, &mut s), gold[t][d][k], "{}", KEY_EXPRS[k]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
#[cfg_attr(miri, ignore = "65,536 shapes are too slow under Miri")]
fn ts44_shape_cap_reached_under_concurrent_ingest() {
    guarded(180, || {
        let engine = Engine::new();
        let e = engine.compile("[$count($), $sum($.*)]").unwrap();
        let per_thread = 10;
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (engine, e, barrier) = (&engine, &e, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for d in 0..per_thread {
                        // 1,000 objects with a new key each: 80,000 key sets in all
                        let text = format!(
                            "[{}]",
                            (0..1000).map(|i| format!("{{\"u_{t}_{d}_{i}\":{i}}}")).collect::<Vec<_>>().join(",")
                        );
                        let doc = engine.parse_json(&text).unwrap();
                        assert_eq!(doc.root().to_json_string().unwrap(), text);
                        assert_eq!(ev(e, &doc, &mut s), "[1000,499500]");
                    }
                });
            }
        });
        let st = engine.stats();
        assert!(st.shapes_full, "{st:?}");
        assert!(st.shapes <= jsonata2rust::runtime::shape::MAX_SHAPES, "{st:?}");
        // dictionary mode from here on, still correct
        let doc = engine.parse_json(r#"[{"after_full": 7}]"#).unwrap();
        assert_eq!(ev(&e, &doc, &mut Scratch::new()), "[1,7]");
    });
}

#[test]
fn ts45_runtime_shapes_under_concurrency() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json("{}").unwrap();
        let e = engine
            .compile("($o := [1..600].{(\"r\" & $string($) & \"_\" & $t): $}; [$count($o), $sum($o.*), $keys($o[0])[0], $keys($o[599])[0]])")
            .unwrap();
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|sc| {
            for t in 0..THREADS {
                let (e, doc, barrier) = (&e, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..iters(3) {
                        let tag = format!("t{t}r{r}");
                        let mut b = Bindings::new();
                        b.set("t", &json!(tag)).unwrap();
                        assert_eq!(
                            as_json(&ev_with(e, doc, &b, &mut s)),
                            json!([600, 180300, format!("r1_{tag}"), format!("r600_{tag}")])
                        );
                    }
                });
            }
        });
        let st = engine.stats();
        assert!(st.runtime_shapes <= jsonata2rust::runtime::shape::MAX_RUNTIME_SHAPES, "{st:?}");
    });
}

// ---------------------------------------------------------------------------------------------
// ts46, ts47: memory
// ---------------------------------------------------------------------------------------------

/// One iteration of the memory workloads: paths, `$eval` texts that cycle through more entries
/// than the cache holds, regex, dates and an ingest.
struct MemWork {
    engine: Engine,
    doc: Document,
    exprs: Vec<Expression>,
    eval: Expression,
    text: String,
}

impl MemWork {
    fn new() -> MemWork {
        let engine = Engine::new();
        let text = orders_json(20, 0);
        let doc = engine.parse_json(&text).unwrap();
        let mut srcs: Vec<&str> = MIX.to_vec();
        srcs.push("$replace($join(orders.customer, ','), /c(\\d)/, function($m){ $m.groups[0] & '!' })");
        srcs.push("$fromMillis(1700000000000 + $count(orders) * 1000, '[Y0001]-[M01]-[D01] [H01]:[m01]')");
        let exprs = compile_all(&engine, &srcs);
        let eval = engine.compile("$eval('$count(orders) + ' & $string($n))").unwrap();
        MemWork { engine, doc, exprs, eval, text }
    }
    fn step(&self, s: &mut Scratch, i: usize) {
        for e in &self.exprs {
            assert!(!ev(e, &self.doc, s).starts_with("ERR"));
        }
        let mut b = Bindings::new();
        b.set("n", &json!((i % 400) as f64)).unwrap();
        assert_eq!(self.eval.evaluate_with(&self.doc, &b, s).unwrap().as_f64(), Some(20.0 + (i % 400) as f64));
        let d = self.engine.parse_json(&self.text).unwrap();
        assert_eq!(
            self.exprs[2].evaluate(&d, s).unwrap().as_f64(),
            self.exprs[2].evaluate(&self.doc, s).unwrap().as_f64()
        );
    }
}

#[test]
#[cfg_attr(miri, ignore = "needs a child process")]
fn ts46_memory_is_steady_over_many_concurrent_iterations() {
    isolated("ts46_memory_is_steady_over_many_concurrent_iterations", || {
        let w = MemWork::new();
        let n = 4;
        let phase = Barrier::new(n + 1);
        let (warm, more) = (300, 2000);
        let (before, after) = std::thread::scope(|sc| {
            for _ in 0..n {
                let (w, phase) = (&w, &phase);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    for i in 0..warm {
                        w.step(&mut s, i);
                    }
                    phase.wait(); // warm
                    phase.wait(); // measured
                    for i in warm..warm + more {
                        w.step(&mut s, i);
                    }
                    phase.wait(); // done
                    phase.wait(); // measured
                });
            }
            phase.wait();
            let before = live_bytes();
            phase.wait();
            phase.wait();
            let after = live_bytes();
            phase.wait();
            (before, after)
        });
        let growth = after - before;
        println!("memory: ts46 live heap {before} -> {after} bytes ({growth:+} over {} evaluations)", n * more * 18);
        assert!(growth <= 512 << 10, "live heap grew by {growth} bytes");
    });
}

#[test]
#[cfg_attr(miri, ignore = "needs a child process")]
fn ts47_memory_is_bounded_under_thread_churn() {
    isolated("ts47_memory_is_bounded_under_thread_churn", || {
        let w = MemWork::new();
        let batch = |k: usize| {
            std::thread::scope(|sc| {
                for t in 0..4 {
                    let w = &w;
                    sc.spawn(move || {
                        let mut s = Scratch::new();
                        for i in 0..5 {
                            w.step(&mut s, k * 20 + t * 5 + i);
                        }
                        // a key no other thread uses
                        let d = w.engine.parse_json(format!(r#"{{"churn_{}": 1}}"#, (k * 4 + t) % 64)).unwrap();
                        assert_eq!(
                            d.root().to_json_string().unwrap(),
                            format!(r#"{{"churn_{}":1}}"#, (k * 4 + t) % 64)
                        );
                    });
                }
            });
        };
        // the first batches fill the `$eval` cache and the 64 churn keys
        for k in 0..20 {
            batch(k);
        }
        let before = live_bytes();
        for k in 20..70 {
            batch(k);
        }
        let after = live_bytes();
        let growth = after - before;
        println!("memory: ts47 live heap {before} -> {after} bytes ({growth:+} over 200 short-lived threads)");
        assert!(growth <= 1 << 20, "live heap grew by {growth} bytes");
    });
}

// ---------------------------------------------------------------------------------------------
// ts48 - ts54: non-blocking
// ---------------------------------------------------------------------------------------------

/// What another thread does while one is blocked (NB-1): every step must complete. `tag` makes the
/// new names unique; `e1`/`fast_doc`/`e1_fast` is the blocked thread's expression and the result
/// it gives without blocking.
fn side_work(engine: &Engine, e1: &Expression, fast_doc: &Document, e1_fast: &str, tag: &str) {
    let mut s = Scratch::new();
    // (a) compile new expressions with new field names
    for i in 0..20 {
        let e = engine.compile(&format!("{tag}_f{i}.x + {i}")).unwrap();
        let d = engine.parse_json(format!(r#"{{"{tag}_f{i}": {{"x": 1}}}}"#)).unwrap();
        assert_eq!(e.evaluate(&d, &mut s).unwrap().as_f64(), Some(1.0 + i as f64));
    }
    // (b) the blocked thread's expression, with another scratch and a non-blocking argument
    assert_eq!(ev(e1, fast_doc, &mut s), e1_fast);
    // (c) another expression
    let other = engine.compile("$sum(items.price) & '/' & $count(items)").unwrap();
    assert_eq!(ev(&other, fast_doc, &mut s), "\"6/3\"");
    // (d) ingest with new keys
    let d = engine.parse_json(format!(r#"{{"{tag}_new_a": 1, "{tag}_new_b": {{"{tag}_c": [1, 2]}}}}"#)).unwrap();
    assert_eq!(ev(&engine.compile(&format!("$sum({tag}_new_b.{tag}_c)")).unwrap(), &d, &mut s), "3");
    // (e) `$eval` (a shared and a new text) and regex built-ins
    let e = engine
        .compile(&format!("[$eval('1 + 2'), $eval('\"{tag}\" & \"!\"'), $replace('abcabc', /b+/, '-'), $match('x1y22', /\\d+/).match]"))
        .unwrap();
    assert_eq!(as_json(&ev(&e, fast_doc, &mut s)), json!([3, format!("{tag}!"), "a-ca-c", "1", "22"]));
    // (f) register a function and use it
    engine.register_function(&format!("reg_{tag}"), "<n:n>", add1).unwrap();
    assert_eq!(ev(&engine.compile(&format!("$reg_{tag}(41)")).unwrap(), fast_doc, &mut s), "42");
    // (g) intern, stats, explain
    let _ = engine.intern(&format!("{tag}_interned"));
    assert!(engine.stats().symbols > 0);
    assert!(!e1.explain().is_empty());
}

const ITEMS: &str = r#"{"mode": "fast", "items": [{"price": 1}, {"price": 2}, {"price": 3}]}"#;
const ITEMS_WAIT: &str = r#"{"mode": "wait", "items": [{"price": 1}, {"price": 2}, {"price": 3}]}"#;

/// Run `work` on its own thread and fail with `what` unless it completes within the bound.
fn must_complete(what: &str, work: impl FnOnce() + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        work();
        let _ = tx.send(());
    });
    match rx.recv_timeout(time_bound(20)) {
        Ok(()) => h.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!(),
        },
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!("{what}: did not complete while another thread was blocked (a lock held across user code?)")
        }
    }
}

static G48: Gate = Gate::new();
gate_native!(gate48, G48);

#[test]
fn ts48_nb1_other_threads_proceed_while_one_is_blocked_in_a_native() {
    guarded(120, || {
        let _open = OpenOnDrop(&G48);
        let engine = Engine::new();
        engine.register_function("gate", "", gate48).unwrap();
        let e1 = Arc::new(engine.compile("$gate(mode) & ':' & $string($count(items))").unwrap());
        let wait_doc = engine.parse_json(ITEMS_WAIT).unwrap();
        let a = {
            let e1 = e1.clone();
            std::thread::spawn(move || ev(&e1, &wait_doc, &mut Scratch::new()))
        };
        assert!(G48.wait_arrived(1, time_bound(20)), "thread A never reached the native");
        {
            let (engine, e1) = (engine.clone(), e1.clone());
            must_complete("thread B's work", move || {
                let fast = engine.parse_json(ITEMS).unwrap();
                side_work(&engine, &e1, &fast, "\"fast:3\"", "b48");
            });
        }
        assert!(!G48.is_open() && G48.arrived() == 1, "A was still blocked during B's work");
        G48.open();
        assert_eq!(a.join().unwrap(), "\"released:3\"");
    });
}

static G49A: Gate = Gate::new();
gate_native!(gate49a, G49A);
static G49B: Gate = Gate::new();
gate_native!(gate49b, G49B);

#[test]
fn ts49_nb1_blocked_inside_eval_code_and_inside_a_regex_callback() {
    guarded(120, || {
        let _open = (OpenOnDrop(&G49A), OpenOnDrop(&G49B));
        let engine = Engine::new();
        engine.register_function("gatea", "", gate49a).unwrap();
        engine.register_function("gateb", "", gate49b).unwrap();
        let in_eval = Arc::new(engine.compile("$eval('$gatea(mode) & \"/\" & $string($count(items))')").unwrap());
        let in_regex = Arc::new(engine.compile("$replace('a-b-c', /-/, function($m){ $gateb(mode) })").unwrap());
        for (gate, e, released, fast) in [
            (&G49A, &in_eval, "\"released/3\"", "\"fast/3\""),
            (&G49B, &in_regex, "\"areleasedbreleasedc\"", "\"afastbfastc\""),
        ] {
            let wait_doc = engine.parse_json(ITEMS_WAIT).unwrap();
            let a = {
                let e = e.clone();
                std::thread::spawn(move || ev(&e, &wait_doc, &mut Scratch::new()))
            };
            assert!(gate.wait_arrived(1, time_bound(20)), "thread A never reached the native");
            {
                let (engine, e, fast) = (engine.clone(), e.clone(), fast.to_string());
                must_complete("thread B's work", move || {
                    let fast_doc = engine.parse_json(ITEMS).unwrap();
                    // the same `$eval` text / the same regex literal as the blocked thread
                    let mut s = Scratch::new();
                    for _ in 0..20 {
                        assert_eq!(ev(&e, &fast_doc, &mut s), fast);
                    }
                    side_work(&engine, &e, &fast_doc, &fast, "b49");
                });
            }
            assert!(!gate.is_open(), "A was still blocked during B's work");
            gate.open();
            assert_eq!(a.join().unwrap(), released);
        }
    });
}

static G50: Gate = Gate::new();
gate_native!(gate50, G50);

#[test]
fn ts50_nb1_seven_threads_blocked_at_once() {
    guarded(120, || {
        let _open = OpenOnDrop(&G50);
        let engine = Engine::new();
        engine.register_function("gate", "", gate50).unwrap();
        let e1 = Arc::new(engine.compile("$gate(mode) & ':' & $string($count(items))").unwrap());
        let blocked = THREADS - 1;
        let hs: Vec<_> = (0..blocked)
            .map(|_| {
                let (e1, engine) = (e1.clone(), engine.clone());
                std::thread::spawn(move || ev(&e1, &engine.parse_json(ITEMS_WAIT).unwrap(), &mut Scratch::new()))
            })
            .collect();
        assert!(
            G50.wait_arrived(blocked, time_bound(20)),
            "only {} of {blocked} threads reached the native",
            G50.arrived()
        );
        {
            let (engine, e1) = (engine.clone(), e1.clone());
            must_complete("the free thread's work", move || {
                let fast = engine.parse_json(ITEMS).unwrap();
                side_work(&engine, &e1, &fast, "\"fast:3\"", "b50");
            });
        }
        assert!(!G50.is_open());
        G50.open();
        for h in hs {
            assert_eq!(h.join().unwrap(), "\"released:3\"");
        }
    });
}

static G51: Gate = Gate::new();
fn announce51<'x>(_c: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    G51.announce();
    Ok(Value::Bool(true))
}

#[test]
fn ts51_nb2_others_proceed_during_a_long_evaluation_stopped_by_a_timeout() {
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("announce", "", announce51).unwrap();
        let ms = if cfg!(debug_assertions) { 8000 } else { 2000 };
        let e = engine
            .compile_with(
                "($s := $announce(); $f := function($n){ $f($n + 1) }; $f(0))",
                with_limits(Limits::new().with_timeout_ms(ms)),
            )
            .unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let a = {
            let (engine, finished) = (engine.clone(), finished.clone());
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let r = ev(&e, &engine.parse_json("{}").unwrap(), &mut Scratch::new());
                finished.store(true, SeqCst);
                (r, t0.elapsed())
            })
        };
        assert!(G51.wait_arrived(1, time_bound(20)), "thread A never started");
        {
            let engine = engine.clone();
            must_complete("thread B's work", move || {
                let e1 = engine.compile("$string($count(items))").unwrap();
                let fast = engine.parse_json(ITEMS).unwrap();
                side_work(&engine, &e1, &fast, "\"3\"", "b51");
            });
        }
        assert!(!finished.load(SeqCst), "B's work was done only after A's evaluation ended (A held a lock?)");
        let (r, took) = a.join().unwrap();
        assert_eq!(r, "ERR D1012");
        assert!(took >= Duration::from_millis(ms), "{took:?}");
    });
}

#[test]
#[cfg_attr(miri, ignore = "a very large compile is too slow under Miri")]
fn ts52_nb2_others_compile_while_one_compiles_a_huge_expression() {
    guarded(240, || {
        let engine = Engine::new();
        let terms = 100_000;
        let big = format!("({}$v{})", (0..terms).map(|i| format!("$v{i} := {i};")).collect::<String>(), terms - 1);
        let finished = Arc::new(AtomicBool::new(false));
        let started = Arc::new(Barrier::new(2));
        let a = {
            let (engine, finished, started) = (engine.clone(), finished.clone(), started.clone());
            std::thread::spawn(move || {
                started.wait();
                let t0 = Instant::now();
                let e = engine.compile(&big).unwrap();
                let took = t0.elapsed();
                finished.store(true, SeqCst);
                assert_eq!(e.evaluate_json("{}").unwrap(), (terms - 1).to_string());
                took
            })
        };
        let doc = engine.parse_json(r#"{"a": 2}"#).unwrap();
        let mut s = Scratch::new();
        started.wait();
        let mut during = 0usize;
        let mut k = 0usize;
        while !finished.load(SeqCst) {
            let e = engine.compile(&format!("($x := small_{}; a + {k})", k % 50)).unwrap();
            assert_eq!(e.evaluate(&doc, &mut s).unwrap().as_f64(), Some(2.0 + k as f64));
            if !finished.load(SeqCst) {
                during += 1;
            }
            k += 1;
        }
        let took = a.join().unwrap();
        println!("ts52: the big compile took {took:?}; {during} small compiles completed meanwhile");
        if took > Duration::from_millis(100) {
            assert!(during >= 1, "no small compile completed during a {took:?} compile");
        }
    });
}

static G53: Gate = Gate::new();
gate_native!(gate53, G53);

#[test]
fn ts53_nb3_drops_while_another_thread_is_blocked_mid_evaluation() {
    guarded(120, || {
        let _open = OpenOnDrop(&G53);
        let engine = Engine::new();
        engine.register_function("gate", "", gate53).unwrap();
        let e2 = engine.compile("$gate(mode) & ':' & $string($count(items))").unwrap();
        let e1 = engine.compile("$sum(items.price)").unwrap();
        let e3 = Arc::new(engine.compile("$count(items[price > 1])").unwrap());
        let doc1 = engine.parse_json(ITEMS).unwrap();
        let a = {
            let engine = engine.clone();
            std::thread::spawn(move || ev(&e2, &engine.parse_json(ITEMS_WAIT).unwrap(), &mut Scratch::new()))
        };
        assert!(G53.wait_arrived(1, time_bound(20)), "thread A never reached the native");
        let stop = Arc::new(AtomicBool::new(false));
        let b = {
            let (engine, e3, stop) = (engine.clone(), e3.clone(), stop.clone());
            std::thread::spawn(move || {
                let d = engine.parse_json(ITEMS).unwrap();
                let mut s = Scratch::new();
                let mut n = 0;
                while !stop.load(SeqCst) || n < 10 {
                    assert_eq!(ev(&e3, &d, &mut s), "2");
                    n += 1;
                }
            })
        };
        let clone = engine.clone();
        must_complete("the drops", move || {
            assert_eq!(ev(&e1, &doc1, &mut Scratch::new()), "6");
            drop(e1);
            drop(doc1);
            drop(clone);
            // a whole other engine
            let other = Engine::new();
            let od = other.parse_json(ITEMS).unwrap();
            let oe = other.compile("$sum(items.price)").unwrap();
            assert_eq!(ev(&oe, &od, &mut Scratch::new()), "6");
            drop((oe, od, other));
        });
        assert!(!G53.is_open(), "A was still blocked during the drops");
        stop.store(true, SeqCst);
        b.join().unwrap();
        G53.open();
        assert_eq!(a.join().unwrap(), "\"released:3\"");
    });
}

static REENTER: OnceLock<(Engine, Expression)> = OnceLock::new();
static REENTER_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Re-enters the engine that evaluates it: compile, ingest, register, evaluate another expression
/// and the calling expression itself.
fn reenter<'x>(ctx: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    let depth = a.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
    if depth >= 1.0 {
        return Ok(ctx.arena.str("leaf"));
    }
    let (engine, caller) = REENTER.get().expect("engine set");
    let n = REENTER_CALLS.fetch_add(1, SeqCst);
    let mut s = Scratch::new();
    let d = engine.parse_json(format!(r#"{{"re_{n}": [1, 2, 3], "x": 1}}"#)).unwrap();
    let inner = engine.compile(&format!("$sum(re_{n})")).unwrap();
    let sum = inner.evaluate(&d, &mut s).map(|v| v.as_f64())?;
    engine.register_function(&format!("re_fn_{n}"), "", one)?;
    let via_new = engine.compile(&format!("$re_fn_{n}()"))?.evaluate(&d, &mut s)?.as_f64();
    let me = caller.evaluate(&d, &mut s)?.as_str().map(|x| x.to_string());
    Ok(ctx.arena.str(&format!("{sum:?}/{via_new:?}/{me:?}")))
}

#[test]
fn ts54_a_native_may_re_enter_the_engine() {
    guarded(120, || {
        let engine = Engine::new();
        engine.register_function("reenter", "", reenter).unwrap();
        let caller = engine.compile("$reenter(x)").unwrap();
        assert!(REENTER.set((engine.clone(), caller)).is_ok());
        let (engine, caller) = REENTER.get().unwrap();
        let doc = engine.parse_json(r#"{"x": 0}"#).unwrap();
        let barrier = Barrier::new(4);
        std::thread::scope(|sc| {
            for _ in 0..4 {
                let (caller, doc, barrier) = (caller, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for _ in 0..iters(10) {
                        assert_eq!(ev(caller, doc, &mut s), "\"Some(6.0)/Some(1.0)/Some(\\\"leaf\\\")\"");
                    }
                });
            }
        });
    });
}

#[test]
#[cfg_attr(miri, ignore = "informational")]
fn ts55_nb4_scaling_is_informational() {
    if std::env::var("J2R_SCALING").as_deref() != Ok("1") {
        println!("ts55: skipped (set J2R_SCALING=1 to measure)");
        return;
    }
    let engine = Engine::new();
    let doc = engine.parse_json(orders_json(200, 0)).unwrap();
    let exprs = compile_all(&engine, MIX);
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let n = cores.min(THREADS);
    let work = 300;
    let run = |threads: usize, same: bool| -> Duration {
        let barrier = Barrier::new(threads);
        let t0 = Instant::now();
        std::thread::scope(|sc| {
            for t in 0..threads {
                let (exprs, doc, barrier) = (&exprs, &doc, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..work {
                        let i = if same { 3 } else { (t + r) % exprs.len() };
                        let _ = ev(&exprs[i], doc, &mut s);
                    }
                });
            }
        });
        t0.elapsed()
    };
    for same in [true, false] {
        let one = run(1, same);
        let many = run(n, same);
        let speedup = n as f64 * one.as_secs_f64() / many.as_secs_f64();
        println!(
            "ts55: {} expression(s): 1 thread {one:?}, {n} threads {many:?} for {n}x the work: speed-up {speedup:.2}x",
            if same { "the same" } else { "different" }
        );
        if cores >= 4 {
            assert!(speedup > 1.3, "speed-up {speedup:.2}x with {n} threads");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// ts56 - ts60: Cranelift
// ---------------------------------------------------------------------------------------------

#[cfg(feature = "cranelift")]
mod jit {
    use super::*;

    const JIT_EXPRS: &[&str] = &[
        "$sum(items.price)",
        "$count(items[price > 50])",
        "$max(items.qty)",
        "$average(items.price)",
        "$sum($map(items, function($i){ $i.price * $i.qty }))",
        "$filter(items, function($i){ $i.price > 5 }).name",
        "$reduce(items.qty, function($a, $b){ $a + $b }, 0)",
        "{\"a\": $sum(items.price), \"b\": $count(items[qty >= 2]), \"c\": $min(items.price)}",
    ];

    /// Inputs the kernels handle, then inputs that make them deopt.
    const PLAIN: &[&str] = &[
        r#"{"items":[{"name":"a","price":10,"qty":2},{"name":"b","price":60,"qty":5},{"name":"c","price":7,"qty":9}]}"#,
        r#"{"items":[{"qty":1,"price":51,"name":"x"},{"qty":3,"price":2.5,"name":"y"}]}"#,
    ];
    const DEOPT: &[&str] = &[
        r#"{"items":[{"name":"a","price":"10","qty":2},{"name":"b","price":60,"qty":5}]}"#,
        r#"{"items":[{"name":"a","price":[1,2],"qty":[2]},{"name":"b","price":60,"qty":5}]}"#,
        r#"{"items":[{"name":"a","qty":2},{"price":null},{"name":"c","price":1e308,"qty":1e308}]}"#,
        r#"{"items":{"name":"one","price":70,"qty":1}}"#,
    ];

    pub(super) fn jit_opts() -> CompileOptions {
        CompileOptions::default().with_cranelift(true)
    }

    fn closure_gold(engine: &Engine, srcs: &[&str], inputs: &[&str]) -> Vec<Vec<String>> {
        let exprs = compile_all(engine, srcs);
        inputs.iter().map(|i| golden_all(&exprs, &engine.parse_json(i).unwrap())).collect()
    }

    fn compile_jit(engine: &Engine, srcs: &[&str]) -> Vec<Expression> {
        srcs.iter().map(|s| engine.compile_with(s, jit_opts()).unwrap()).collect()
    }

    #[test]
    fn ts56_jit_expressions_shared_with_deopt_on_some_threads() {
        guarded(120, || {
            let engine = Engine::new();
            let inputs: Vec<&str> = PLAIN.iter().chain(DEOPT.iter()).copied().collect();
            let gold = closure_gold(&engine, JIT_EXPRS, &inputs);
            let jits = compile_jit(&engine, JIT_EXPRS);
            assert!(jits.iter().all(|e| !e.explain().contains("no eligible sites")), "{}", jits[0].explain());
            let docs: Vec<Document> = inputs.iter().map(|i| engine.parse_json(i).unwrap()).collect();
            let jsons: Vec<serde_json::Value> = inputs.iter().map(|i| serde_json::from_str(i).unwrap()).collect();
            let barrier = Barrier::new(THREADS);
            std::thread::scope(|sc| {
                for t in 0..THREADS {
                    let (jits, docs, jsons, gold, barrier) = (&jits, &docs, &jsons, &gold, &barrier);
                    sc.spawn(move || {
                        let mut s = Scratch::new();
                        barrier.wait();
                        for r in 0..iters(300) {
                            // even threads: kernel-friendly documents; odd threads: deopting ones
                            let k = if t % 2 == 0 { r % PLAIN.len() } else { PLAIN.len() + r % DEOPT.len() };
                            for (x, e) in jits.iter().enumerate() {
                                assert_eq!(ev(e, &docs[k], &mut s), gold[k][x], "{} input {k}", JIT_EXPRS[x]);
                                if t % 4 == 1 {
                                    assert_eq!(
                                        as_json(&ev_serde(e, &jsons[k], &mut s)),
                                        as_json(&gold[k][x]),
                                        "serde {}",
                                        JIT_EXPRS[x]
                                    );
                                }
                            }
                        }
                    });
                }
            });
        });
    }

    #[test]
    fn ts57_jit_expressions_compiled_concurrently() {
        guarded(120, || {
            let engine = Engine::new();
            let gold = closure_gold(&engine, JIT_EXPRS, PLAIN);
            let barrier = Barrier::new(THREADS);
            std::thread::scope(|sc| {
                for t in 0..THREADS {
                    let (engine, gold, barrier) = (&engine, &gold, &barrier);
                    sc.spawn(move || {
                        let mut s = Scratch::new();
                        let docs: Vec<Document> = PLAIN.iter().map(|i| engine.parse_json(i).unwrap()).collect();
                        barrier.wait();
                        for r in 0..iters(6) {
                            let jits = compile_jit(engine, JIT_EXPRS);
                            // a per-thread expression with its own field name
                            let own = engine.compile_with(&format!("$sum(items.p_{t}_{r})"), jit_opts()).unwrap();
                            assert!(own.explain().contains("cranelift: "), "{}", own.explain());
                            let d = engine
                                .parse_json(format!(r#"{{"items":[{{"p_{t}_{r}":1}},{{"p_{t}_{r}":{t}}}]}}"#))
                                .unwrap();
                            assert_eq!(ev(&own, &d, &mut s), (1 + t).to_string());
                            for (k, doc) in docs.iter().enumerate() {
                                for (x, e) in jits.iter().enumerate() {
                                    assert_eq!(ev(e, doc, &mut s), gold[k][x], "{}", JIT_EXPRS[x]);
                                }
                            }
                        }
                    });
                }
            });
        });
    }

    static G58: Gate = Gate::new();
    gate_native!(gate58, G58);

    #[test]
    fn ts58_jit_expressions_dropped_while_other_kernels_run() {
        guarded(120, || {
            let _open = OpenOnDrop(&G58);
            let engine = Engine::new();
            engine.register_function("gate", "", gate58).unwrap();
            let gold = Arc::new(closure_gold(&engine, JIT_EXPRS, PLAIN));
            let keep = Arc::new(compile_jit(&engine, JIT_EXPRS));
            // one thread blocked inside a JIT expression with kernels
            let z = engine.compile_with("{\"s\": $sum(items.price), \"g\": $gate(mode)}", jit_opts()).unwrap();
            let blocked = {
                let engine = engine.clone();
                std::thread::spawn(move || ev(&z, &engine.parse_json(ITEMS_WAIT).unwrap(), &mut Scratch::new()))
            };
            assert!(G58.wait_arrived(1, time_bound(20)), "the blocked thread never reached the native");
            let stop = Arc::new(AtomicBool::new(false));
            let (ready_tx, ready_rx) = mpsc::channel();
            let hs: Vec<_> = (0..THREADS - 2)
                .map(|t| {
                    let (engine, keep, gold, stop, ready) =
                        (engine.clone(), keep.clone(), gold.clone(), stop.clone(), ready_tx.clone());
                    std::thread::spawn(move || {
                        let docs: Vec<Document> = PLAIN.iter().map(|i| engine.parse_json(i).unwrap()).collect();
                        let mut s = Scratch::new();
                        let mut n = 0usize;
                        while !stop.load(SeqCst) || n < 20 {
                            let (x, k) = ((t + n) % keep.len(), n % docs.len());
                            assert_eq!(ev(&keep[x], &docs[k], &mut s), gold[k][x]);
                            if n == 0 {
                                ready.send(()).unwrap();
                            }
                            n += 1;
                        }
                    })
                })
                .collect();
            for _ in 0..THREADS - 2 {
                ready_rx.recv_timeout(time_bound(30)).expect("evaluator started");
            }
            {
                let (engine, gold) = (engine.clone(), gold.clone());
                must_complete("compiling, running and dropping JIT expressions", move || {
                    let docs: Vec<Document> = PLAIN.iter().map(|i| engine.parse_json(i).unwrap()).collect();
                    let mut s = Scratch::new();
                    for r in 0..iters(30) {
                        let x = r % JIT_EXPRS.len();
                        let e = engine.compile_with(JIT_EXPRS[x], jit_opts()).unwrap();
                        assert_eq!(ev(&e, &docs[r % docs.len()], &mut s), gold[r % docs.len()][x]);
                        drop(e); // frees this expression's code memory
                    }
                });
            }
            assert!(!G58.is_open(), "the blocked thread was still blocked during the drops");
            stop.store(true, SeqCst);
            for h in hs {
                h.join().unwrap();
            }
            G58.open();
            assert_eq!(as_json(&blocked.join().unwrap()), json!({"s": 6, "g": "released"}));
        });
    }

    static G59: Gate = Gate::new();
    gate_native!(gate59, G59);

    #[test]
    fn ts59_nb1_blocked_inside_a_jit_expression() {
        guarded(120, || {
            let _open = OpenOnDrop(&G59);
            let engine = Engine::new();
            engine.register_function("gate", "", gate59).unwrap();
            let src = "{\"s\": $sum(items.price), \"c\": $count(items[price > 1]), \"g\": $gate(mode)}";
            let z = Arc::new(engine.compile_with(src, jit_opts()).unwrap());
            assert!(z.explain().contains("Sum("), "{}", z.explain());
            let a = {
                let (engine, z) = (engine.clone(), z.clone());
                std::thread::spawn(move || ev(&z, &engine.parse_json(ITEMS_WAIT).unwrap(), &mut Scratch::new()))
            };
            assert!(G59.wait_arrived(1, time_bound(20)), "thread A never reached the native");
            {
                let (engine, z) = (engine.clone(), z.clone());
                must_complete("thread B's work", move || {
                    let fast = engine.parse_json(ITEMS).unwrap();
                    let want = "{\"s\":6,\"c\":2,\"g\":\"fast\"}";
                    side_work(&engine, &z, &fast, want, "b59");
                    let e = engine.compile_with("$max(items.price) + $sum(items.price)", jit_opts()).unwrap();
                    assert_eq!(ev(&e, &fast, &mut Scratch::new()), "9");
                });
            }
            assert!(!G59.is_open());
            G59.open();
            assert_eq!(a.join().unwrap(), "{\"s\":6,\"c\":2,\"g\":\"released\"}");
        });
    }

    #[test]
    fn ts60_jit_inline_caches_retargeted_by_every_thread() {
        guarded(120, || {
            let engine = Engine::new();
            let wide: String = (0..140).map(|k| format!("\"w{k}\":{k},")).collect();
            let inputs: Vec<String> = vec![
                r#"{"items":[{"price":1,"qty":2},{"qty":3,"price":4},{"z":0,"price":5,"qty":1}]}"#.to_string(),
                r#"{"items":[{"qty":2,"price":8},{"price":1,"qty":7,"name":"n"}]}"#.to_string(),
                format!(r#"{{"items":[{{{wide}"price":3,"qty":3}},{{"price":9,"qty":1}}]}}"#),
                r#"{"items":[{"a":1,"b":2,"price":6,"qty":2},{"price":2.5,"qty":4,"c":[1]}]}"#.to_string(),
            ];
            let srcs = [
                "$sum(items.price)",
                "$count(items[price > 3])",
                "$sum($map(items, function($i){ $i.price * $i.qty }))",
            ];
            let refs: Vec<&str> = inputs.iter().map(|s| s.as_str()).collect();
            let gold = closure_gold(&engine, &srcs, &refs);
            let jits = compile_jit(&engine, &srcs);
            let docs: Vec<Document> = inputs.iter().map(|i| engine.parse_json(i).unwrap()).collect();
            let barrier = Barrier::new(THREADS);
            std::thread::scope(|sc| {
                for t in 0..THREADS {
                    let (jits, docs, gold, barrier) = (&jits, &docs, &gold, &barrier);
                    sc.spawn(move || {
                        let mut s = Scratch::new();
                        barrier.wait();
                        for r in 0..iters(1000) {
                            let k = (r + t) % docs.len();
                            for (x, e) in jits.iter().enumerate() {
                                assert_eq!(ev(e, &docs[k], &mut s), gold[k][x], "{} input {k}", srcs[x]);
                            }
                        }
                    });
                }
            });
        });
    }
}
