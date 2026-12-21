//! Sharing one engine, expression and document between worker threads.
//!
//! `Engine`, `Expression`, `Document` and `Bindings` are `Send + Sync`; every thread owns its
//! `Scratch`. Run with `cargo run --example threads`.
use std::sync::Arc;
use std::thread;

use jsonata2rust::{Document, Engine, Expression, Scratch};

fn main() {
    let engine = Engine::new();
    let expr: Arc<Expression> = Arc::new(engine.compile("$sum(items[price > $threshold].price)").unwrap());
    let doc: Arc<Document> =
        Arc::new(engine.parse_json(r#"{"items":[{"price":5},{"price":15},{"price":25},{"price":35}]}"#).unwrap());

    let workers: Vec<_> = (0..4)
        .map(|id| {
            let (expr, doc) = (Arc::clone(&expr), Arc::clone(&doc));
            thread::spawn(move || {
                // One scratch per thread, reused for every evaluation. After warm-up the
                // evaluation takes (almost) nothing from the allocator.
                let mut scratch = Scratch::new();
                let mut b = expr.bindings();
                let mut total = 0.0;
                for round in 0..1000 {
                    b.set("threshold", &serde_json::json!((id * 10 + round % 3) as f64)).unwrap();
                    total += expr.evaluate_with(&doc, &b, &mut scratch).unwrap().as_f64().unwrap_or(0.0);
                }
                (id, total)
            })
        })
        .collect();

    for w in workers {
        let (id, total) = w.join().unwrap();
        println!("worker {id}: {total}");
    }

    // Compiling and ingesting concurrently on one engine is also fine.
    thread::scope(|s| {
        for i in 0..4 {
            let engine = &engine;
            s.spawn(move || {
                let e = engine.compile(&format!("a + {i}")).unwrap();
                let d = engine.parse_json(format!(r#"{{"a": {}}}"#, i * 100)).unwrap();
                let out = e.evaluate(&d, &mut Scratch::new()).unwrap().as_f64();
                println!("compiled on thread {i}: {out:?}");
            });
        }
    });

    // Recursive (non-tail) JSONata functions use native stack, roughly 3 KB per call level;
    // evaluate such expressions on threads with at least 8 MiB of stack:
    //   thread::Builder::new().stack_size(16 << 20).spawn(...)
}
