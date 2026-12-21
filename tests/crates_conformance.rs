//! Scores the two existing Rust crates (`jsonata` 0.0.0, `jsonata-core` 2.3.4) on the vendored
//! official suite with the same generic runner used for jsonata2rust (SPEC 8.1 "conformance
//! context"). Custom `main` (harness = false) so it can re-exec itself as an isolated child.
//!
//!   cargo test --release --test crates_conformance -- --adapter all
//!   cargo test --release --test crates_conformance -- --adapter jsonata-core --filter function-sort
//!
//! Output: text table on stdout, JSON in `target/conformance/<adapter>.json`.
//! Without arguments (plain `cargo test`) it prints usage and succeeds, since it is a measurement
//! of third-party crates, not a gate.
mod common;

use common::adapters::CRATE_ADAPTERS;
use common::{isolate, report::Summary};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = arg_value(&args, "--filter");

    if let Some(adapter) = arg_value(&args, "--child") {
        let from = arg_value(&args, "--from").and_then(|v| v.parse().ok()).unwrap_or(0);
        isolate::child_main(&adapter, from, filter.as_deref());
    }

    let Some(which) = arg_value(&args, "--adapter") else {
        println!("usage: cargo test --release --test crates_conformance -- --adapter <jsonata|jsonata-core|all> [--filter SUBSTR] [--list-failures]");
        return;
    };
    let names: Vec<&str> = if which == "all" { CRATE_ADAPTERS.to_vec() } else { vec![which.as_str()] };
    let list_failures = args.iter().any(|a| a == "--list-failures");
    for name in names {
        let results = isolate::run_isolated(name, filter.as_deref());
        let summary = Summary::new(name, results);
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("conformance")
            .join(format!("{name}.json"));
        summary.write_json(&out).expect("write summary");
        print!("{}", summary.text_table(list_failures));
        println!("(JSON: {})", out.display());
    }
}
