//! Compile time with and without the Cranelift option.
//!
//! `cargo run --release --features cranelift --example compile_time`
//!
//! Compiles each expression many times (a fresh `Engine` per round, so the interner and shape
//! table start empty) and prints the median per compile.

use jsonata2rust::{CompileOptions, Engine};
use std::time::Instant;

fn median_us(expr: &str, jit: bool) -> f64 {
    let mut samples = Vec::new();
    for _ in 0..41 {
        let engine = Engine::new();
        let opts = CompileOptions::default().with_cranelift(jit);
        let t = Instant::now();
        let e = engine.compile_with(expr, opts).expect("compile");
        samples.push(t.elapsed().as_secs_f64() * 1e6);
        drop(e);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[samples.len() / 2]
}

fn main() {
    let family = std::fs::read_to_string("benches/fixtures/analytical.jsonata").expect("run from the crate root");
    let cases: Vec<(&str, String)> = vec![
        ("orders/path", "Account.Order.Product.ProductID".into()),
        ("large/sum", "$sum(items.price)".into()),
        ("large/filter", "$count(items[price > 50 and qty < 5])".into()),
        ("hof/reduce", "$reduce(n, function($a, $b){ $a + $b })".into()),
        ("orders/aggregate", "$sum(Account.Order.Product.(Price * Quantity))".into()),
        ("family/analytical", family),
        // 16 kernels in one expression (all kernels of an expression share one code image)
        ("16 aggregates", {
            let parts: Vec<String> = (0..16).map(|i| format!("\"s{i}\": $sum(items.(price * {}))", i + 1)).collect();
            format!("{{{}}}", parts.join(", "))
        }),
    ];
    println!("{:<20} {:>14} {:>14} {:>8}", "expression", "closures", "+ Cranelift", "factor");
    for (name, expr) in &cases {
        let (a, b) = (median_us(expr, false), median_us(expr, true));
        println!("{name:<20} {:>11.0} us {:>11.0} us {:>7.1}x", a, b, b / a);
    }
}
