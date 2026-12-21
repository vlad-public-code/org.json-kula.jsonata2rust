//! Quick start: compile once, ingest a document, evaluate with a reused scratch.
//!
//! Run with `cargo run --example quickstart`.
use jsonata2rust::{Engine, Scratch};

fn main() {
    // Once per process: owns the key interner and the object shapes.
    let engine = Engine::new();

    // Once per expression (may take a few milliseconds).
    let expr = engine
        .compile("{ 'customer': customer, 'total': $sum(items.(price * qty)), 'lines': $count(items) }")
        .expect("expression compiles");

    // Once per thread, reused for every evaluation.
    let mut scratch = Scratch::new();

    // Input kind 1: JSON text or bytes, ingested into a `Document`.
    let doc = engine
        .parse_json(r#"{"customer":"ACME","items":[{"price":9.5,"qty":2},{"price":3,"qty":4}]}"#)
        .expect("valid JSON");
    let out = expr.evaluate(&doc, &mut scratch).expect("evaluates");
    println!("document input   -> {}", out.to_json_string().unwrap());

    // Input kind 2: a serde_json::Value you already hold, evaluated in place without ingest.
    let json = serde_json::json!({"customer": "Initech", "items": [{"price": 1.5, "qty": 10}]});
    let out = expr.evaluate_serde(&json, &mut scratch).expect("evaluates");
    println!("serde_json input -> {}", out.to_json_string().unwrap());

    // The result borrows the scratch; convert it to an owned value to keep it.
    let owned: serde_json::Value = expr.evaluate(&doc, &mut scratch).unwrap().to_serde().unwrap();
    println!("owned total      = {}", owned["total"]);

    // `undefined` results are `Value::Undefined`, errors carry the JSONata code.
    let missing = engine.compile("nothing.here").unwrap();
    println!("undefined?       = {}", missing.evaluate(&doc, &mut scratch).unwrap().is_undefined());
    let bad = engine.compile("'a' + 1").unwrap();
    let err = bad.evaluate(&doc, &mut scratch).unwrap_err();
    println!("error            = {} (code {}, position {})", err.message, err.code, err.position);

    // See which specialisations the compiler applied.
    println!("\n{}", expr.explain());
}
