//! Thread-safety tests (SPEC D12): auto-trait assertions and concurrent stress tests.
//!
//! Every stress test runs under a watchdog (`guarded`) so a deadlock fails the test instead of
//! hanging the build. Iteration counts shrink under Miri (`cfg!(miri)`); set `J2R_STRESS=<n>` to
//! scale them (default 100).
#![allow(clippy::needless_update)] // CompileOptions may grow fields; keep `..Default::default()`
use std::sync::mpsc;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use jsonata2rust::{Bindings, Document, Engine, Expression, Scratch};
use serde_json::json;

fn scale() -> usize {
    std::env::var("J2R_STRESS").ok().and_then(|s| s.parse().ok()).unwrap_or(100)
}
fn threads() -> usize {
    if cfg!(miri) {
        4
    } else {
        16
    }
}
fn iters(base: usize) -> usize {
    if cfg!(miri) {
        2
    } else {
        (base * scale() / 20).max(1)
    }
}

/// Run `f` on a helper thread; fail if it does not finish in `secs` (deadlock guard).
fn guarded<F: FnOnce() + Send + 'static>(secs: u64, f: F) {
    let secs = if cfg!(miri) { secs * 200 } else { secs };
    let (tx, rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(()) => h.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            // the body panicked: surface its panic
            h.join().unwrap();
            unreachable!()
        }
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("deadlock suspected: no completion within {secs}s"),
    }
}

// ---------------------------------------------------------------------------------------------
// auto traits
// ---------------------------------------------------------------------------------------------

fn assert_send_sync<T: Send + Sync>() {}
fn assert_send<T: Send>() {}

#[test]
fn auto_traits_positive() {
    assert_send_sync::<Engine>();
    assert_send_sync::<Expression>();
    assert_send_sync::<Document>();
    assert_send_sync::<Bindings>();
    assert_send::<Scratch>();
}

// `Scratch` must NOT be `Sync` (it owns a single-threaded bump arena and a `RefCell`). The
// "ambiguous if Sync" trick: the call below is ambiguous (a compile error) exactly when `T: Sync`.
trait AmbiguousIfSync<A> {
    fn check() {}
}
impl<T: ?Sized> AmbiguousIfSync<()> for T {}
impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}

#[test]
fn scratch_is_not_sync() {
    <Scratch as AmbiguousIfSync<_>>::check();
}

// ---------------------------------------------------------------------------------------------
// fixtures
// ---------------------------------------------------------------------------------------------

fn orders_json(n: usize) -> String {
    let mut items = Vec::new();
    for i in 0..n {
        items.push(json!({
            "id": i,
            "customer": format!("c{}", i % 7),
            "price": (i % 13) as f64 + 0.5,
            "qty": (i % 5) + 1,
            "tags": ["a", "b", format!("t{}", i % 3)],
            "ship": {"city": format!("city{}", i % 4), "zip": 10000 + i},
        }));
    }
    json!({"orders": items, "name": "Shop \u{00e9}\u{4e2d}"}).to_string()
}

const EXPRS: &[&str] = &[
    "$sum(orders.(price * qty))",
    "orders[price > 6].customer",
    "$count(orders[qty >= 3])",
    "orders{customer: $sum(price)}",
    "$map(orders, function($o){ $o.id * 2 })[[0..4]]",
    "orders^(>price)[0].id",
    "$join(orders.ship.city, ',')",
    "$uppercase(name) & ' ' & $string($count(orders))",
    "orders.tags[0]",
    "$reduce(orders.qty, function($a, $b){ $a + $b })",
    "$distinct(orders.ship.city)",
    "orders.{'id': id, 'z': ship.zip}[id = 3]",
    "$sort(orders.price)[-1]",
    "$filter(orders, function($o){ $o.qty = 2 }).id",
    "($f := function($n){ $n <= 1 ? 1 : $n * $f($n - 1) }; $f(10))",
];

fn golden(engine: &Engine, doc: &Document, expr: &str) -> String {
    let e = engine.compile(expr).unwrap();
    let mut s = Scratch::new();
    run(&e, doc, &mut s)
}

fn run(e: &Expression, doc: &Document, s: &mut Scratch) -> String {
    match e.evaluate(doc, s) {
        Ok(v) => v.to_json_string().unwrap(),
        Err(err) => format!("ERR {}", err.code),
    }
}

// ---------------------------------------------------------------------------------------------
// stress tests
// ---------------------------------------------------------------------------------------------

#[test]
fn shared_expression_shared_document() {
    guarded(240, || {
        let engine = Engine::new();
        let doc = engine.parse_json(orders_json(if cfg!(miri) { 8 } else { 60 })).unwrap();
        let exprs: Vec<Expression> = EXPRS.iter().map(|e| engine.compile(e).unwrap()).collect();
        let gold: Vec<String> = EXPRS.iter().map(|e| golden(&engine, &doc, e)).collect();
        let n = threads();
        let barrier = Barrier::new(n);
        let rounds = iters(300);
        std::thread::scope(|sc| {
            for t in 0..n {
                let (exprs, gold, doc, barrier) = (&exprs, &gold, &doc, &barrier);
                sc.spawn(move || {
                    let mut scratch = Scratch::new();
                    barrier.wait();
                    for r in 0..rounds {
                        // different threads walk the expressions in different orders
                        for k in 0..exprs.len() {
                            let i = (k + t + r) % exprs.len();
                            assert_eq!(run(&exprs[i], doc, &mut scratch), gold[i], "expr {}", EXPRS[i]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
fn expression_in_arc_moved_across_threads() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = Arc::new(engine.parse_json(orders_json(30)).unwrap());
        let expr = Arc::new(engine.compile("$sum(orders.(price * qty))").unwrap());
        let gold = golden(&engine, &doc, "$sum(orders.(price * qty))");
        drop(engine); // documents and expressions keep the engine storage alive
        let handles: Vec<_> = (0..threads())
            .map(|_| {
                let (expr, doc, gold) = (expr.clone(), doc.clone(), gold.clone());
                std::thread::spawn(move || {
                    let mut s = Scratch::new();
                    for _ in 0..iters(500) {
                        assert_eq!(run(&expr, &doc, &mut s), gold);
                    }
                    // the scratch itself moves to another thread and keeps working
                    let h = std::thread::spawn(move || {
                        let mut s = s;
                        assert_eq!(run(&expr, &doc, &mut s), gold);
                    });
                    h.join().unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    });
}

#[test]
fn concurrent_compile_and_ingest_on_one_engine() {
    guarded(240, || {
        let engine = Engine::new();
        let n = threads();
        let barrier = Barrier::new(n);
        let rounds = iters(40);
        std::thread::scope(|sc| {
            for t in 0..n {
                let (engine, barrier) = (&engine, &barrier);
                sc.spawn(move || {
                    barrier.wait();
                    let mut scratch = Scratch::new();
                    for r in 0..rounds {
                        // keys unique per (thread, round) force interner and shape-table growth;
                        // keys shared across threads force the transition-cache race paths
                        let own = format!("k_{t}_{r}");
                        let text = format!(
                            r#"{{"shared":{{"a":1,"b":2}},"{own}":[{{"x":{t},"y":{r}}},{{"y":{r},"x":{t}}}],"list":[{{"p":1,"q":2}},{{"q":3,"p":4}}]}}"#
                        );
                        let doc = engine.parse_json(&text).unwrap();
                        let e = engine
                            .compile(&format!("$sum({own}.x) + $sum({own}.y) + shared.a + $count(list.p)"))
                            .unwrap();
                        let want = (2 * t + 2 * r + 1 + 2) as f64;
                        let got = e.evaluate(&doc, &mut scratch).unwrap();
                        assert_eq!(got.as_f64(), Some(want));
                        let e2 = engine.compile("list[p > 1].q").unwrap();
                        assert_eq!(e2.evaluate(&doc, &mut scratch).unwrap().to_json_string().unwrap(), "3");
                    }
                });
            }
        });
    });
}

#[test]
fn concurrent_ingest_of_same_text() {
    guarded(120, || {
        let engine = Engine::new();
        let text = orders_json(40);
        let n = threads();
        let outs: Vec<String> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..n)
                .map(|_| {
                    let (engine, text) = (&engine, &text);
                    sc.spawn(move || {
                        let mut last = String::new();
                        for _ in 0..iters(60) {
                            let d = engine.parse_json(text).unwrap();
                            last = d.root().to_json_string().unwrap();
                        }
                        last
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let want: serde_json::Value = serde_json::from_str(&text).unwrap();
        for o in outs {
            let got: serde_json::Value = serde_json::from_str(&o).unwrap();
            assert_eq!(got, want);
        }
    });
}

#[test]
fn shared_engine_eval_across_threads() {
    guarded(240, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"a": 10, "b": {"c": [1,2,3]}}"#).unwrap();
        let n = threads();
        let barrier = Barrier::new(n);
        let rounds = iters(100);
        std::thread::scope(|sc| {
            for t in 0..n {
                let (engine, doc, barrier) = (&engine, &doc, &barrier);
                sc.spawn(move || {
                    // each thread compiles its own expression on the shared engine; the inner
                    // $eval strings overlap between threads (shared $eval cache)
                    let e = engine.compile("$eval('a + ' & $string($n) & ' + $sum(b.c)')").unwrap();
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..rounds {
                        let nn = ((t + r) % 5) as f64;
                        let mut b = e.bindings();
                        b.set("n", &json!(nn)).unwrap();
                        let v = e.evaluate_with(doc, &b, &mut s).unwrap();
                        assert_eq!(v.as_f64(), Some(10.0 + nn + 6.0));
                    }
                });
            }
        });
    });
}

#[test]
fn inline_cache_race_alternating_shapes() {
    guarded(240, || {
        let engine = Engine::new();
        // one field-access site (`x`) sees many shapes; each thread starts at another phase
        let shapes = [
            r#"{"x":1,"y":2}"#,
            r#"{"y":3,"x":4}"#,
            r#"{"x":5}"#,
            r#"{"z":0,"y":3,"x":6}"#,
            r#"{"w":1,"x":7,"y":0}"#,
            r#"{"q":1}"#,
        ];
        let text = format!(r#"{{"items":[{}]}}"#, shapes.join(","));
        let doc = engine.parse_json(&text).unwrap();
        let e = engine.compile("items.x").unwrap();
        let sum = engine.compile("$sum(items.x) + $count(items[x > 4])").unwrap();
        let gold_e = golden(&engine, &doc, "items.x");
        let gold_sum = golden(&engine, &doc, "$sum(items.x) + $count(items[x > 4])");
        assert_eq!(gold_e, "[1,4,5,6,7]");
        // single-object docs of different shapes against the same site
        let singles: Vec<Document> = shapes.iter().map(|s| engine.parse_json(s).unwrap()).collect();
        let xe = engine.compile("x").unwrap();
        let single_gold: Vec<String> = singles.iter().map(|d| golden(&engine, d, "x")).collect();
        let n = threads();
        let barrier = Barrier::new(n);
        let rounds = iters(2000);
        std::thread::scope(|sc| {
            for t in 0..n {
                let (e, sum, xe, doc, singles, single_gold, gold_e, gold_sum, barrier) =
                    (&e, &sum, &xe, &doc, &singles, &single_gold, &gold_e, &gold_sum, &barrier);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    barrier.wait();
                    for r in 0..rounds {
                        assert_eq!(&run(e, doc, &mut s), gold_e);
                        assert_eq!(&run(sum, doc, &mut s), gold_sum);
                        let k = (r + t) % singles.len();
                        assert_eq!(run(xe, &singles[k], &mut s), single_gold[k]);
                    }
                });
            }
        });
    });
}

#[test]
fn foreign_serde_value_shared_by_reference() {
    guarded(240, || {
        let engine = Engine::new();
        let text = orders_json(if cfg!(miri) { 8 } else { 50 });
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let doc = engine.parse_json(&text).unwrap();
        let exprs: Vec<Expression> = EXPRS.iter().map(|e| engine.compile(e).unwrap()).collect();
        let gold: Vec<String> = EXPRS.iter().map(|e| golden(&engine, &doc, e)).collect();
        let n = threads();
        let rounds = iters(150);
        std::thread::scope(|sc| {
            for t in 0..n {
                let (exprs, gold, json) = (&exprs, &gold, &json);
                sc.spawn(move || {
                    let mut s = Scratch::new();
                    for r in 0..rounds {
                        let i = (t + r) % exprs.len();
                        let got = match exprs[i].evaluate_serde(json, &mut s) {
                            Ok(v) => v.to_json_string().unwrap(),
                            Err(e) => format!("ERR {}", e.code),
                        };
                        // key order of foreign objects is the caller map's order: compare as JSON
                        if got.starts_with('{') || got.starts_with('[') {
                            let a: serde_json::Value = serde_json::from_str(&got).unwrap();
                            let b: serde_json::Value = serde_json::from_str(&gold[i]).unwrap();
                            assert_eq!(a, b, "{}", EXPRS[i]);
                        } else {
                            assert_eq!(got, gold[i], "{}", EXPRS[i]);
                        }
                    }
                });
            }
        });
    });
}

#[test]
fn shared_bindings_by_reference() {
    guarded(120, || {
        let engine = Engine::new();
        let doc = engine.parse_json(r#"{"v": 2}"#).unwrap();
        let e = engine.compile("v * $rate + $obj.k").unwrap();
        let mut b = e.bindings();
        b.set("rate", &json!(2.5)).unwrap();
        b.set("obj", &json!({"k": 1})).unwrap();
        std::thread::scope(|sc| {
            for _ in 0..threads() {
                sc.spawn(|| {
                    let mut s = Scratch::new();
                    for _ in 0..iters(500) {
                        assert_eq!(e.evaluate_with(&doc, &b, &mut s).unwrap().as_f64(), Some(6.0));
                    }
                });
            }
        });
    });
}

#[test]
fn limits_and_errors_under_concurrency() {
    guarded(120, || {
        use jsonata2rust::{CompileOptions, Limits};
        let engine = Engine::new();
        let opts = CompileOptions::default().with_limits(Limits::new().with_max_depth(50));
        let e = engine.compile_with("($f := function($n){ 1 + $f($n + 1) }; $f(0))", opts).unwrap();
        let doc = engine.parse_json("null").unwrap();
        std::thread::scope(|sc| {
            for _ in 0..threads() {
                sc.spawn(|| {
                    let mut s = Scratch::new();
                    for _ in 0..iters(50) {
                        assert_eq!(e.evaluate(&doc, &mut s).unwrap_err().code, "D1011");
                    }
                });
            }
        });
    });
}
