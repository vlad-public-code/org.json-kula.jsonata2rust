//! External variables: `$name` references the expression does not define itself.
//!
//! Run with `cargo run --example bindings`.
use jsonata2rust::{Engine, Scratch};
use serde_json::json;

fn main() {
    let engine = Engine::new();
    let expr = engine
        .compile("orders[price > $minPrice].{ 'id': id, 'gross': price * (1 + $vat), 'region': $region.name }")
        .unwrap();
    let doc = engine.parse_json(r#"{"orders":[{"id":1,"price":5},{"id":2,"price":20},{"id":3,"price":50}]}"#).unwrap();

    let mut scratch = Scratch::new();

    // Bind JSON values by name; they are copied into the bindings once and read in place.
    let mut b = expr.bindings();
    b.set("minPrice", &json!(10)).unwrap();
    b.set("vat", &json!(0.2)).unwrap();
    b.set("region", &json!({"name": "EU", "code": 3})).unwrap();
    let out = expr.evaluate_with(&doc, &b, &mut scratch).unwrap();
    println!("{}", out.to_json_string().unwrap());

    // Rebinding replaces the value; a Bindings can be reused for many evaluations and shared
    // by reference between threads.
    b.set("minPrice", &json!(30)).unwrap();
    let out = expr.evaluate_with(&doc, &b, &mut scratch).unwrap();
    println!("{}", out.to_json_string().unwrap());

    // An unbound variable is simply undefined, as in JSONata.
    let e = engine.compile("$missing").unwrap();
    let doc = engine.parse_json("{}").unwrap();
    println!("unbound variable undefined: {}", e.evaluate(&doc, &mut scratch).unwrap().is_undefined());
}
