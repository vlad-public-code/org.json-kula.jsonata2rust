//! SPEC 8.1: reproducible performance comparison of jsonata2rust (feature `conformance-tests`) with the two
//! existing Rust implementations, `jsonata` 0.0.0 and `jsonata-core` 2.3.4.
//!
//!   cargo bench --bench comparison                      # the two existing crates
//!   cargo bench --features conformance-tests --bench comparison      # plus jsonata2rust (needs the evaluator)
//!   J2R_BENCH_CASES=family,hof cargo bench --bench comparison    # only cases whose id contains one of these
//!   J2R_BENCH_SKIP=jsonata ...                           # leave a subject out (by name)
//!   J2R_BENCH_FAST=1 ...                                 # short smoke run (not for publishing numbers)
//!   J2R_BENCH_MEMORY_ONLY=1 ...                          # only the heap probes and the same-answer check
//!
//! Rules implemented (SPEC 8.1):
//! * every crate compiles the expression once, OUTSIDE the timed region;
//! * per crate two figures: `eval` (the crate's fastest pre-parsed input form) and `e2e` (JSON bytes
//!   to JSON bytes); jsonata2rust has both input kinds (`.doc`, `.serde`);
//! * same answer first: each crate's output is compared (deep equality, key order ignored) with
//!   `benches/fixtures/expected/<case>.json`, produced by the reference JS implementation; a crate
//!   that cannot evaluate a case or returns a different answer is EXCLUDED for that case, never
//!   silently dropped, and the exclusion is listed in the metadata file and the printed summary;
//! * cases: the shared family fixture, the reduced variant all three crates support, micro-benchmarks;
//! * also reported: compile time, ingest, serialise, heap use (counting allocator);
//! * raw criterion output stays in `target/criterion`; `comparison_meta.json` (exclusions, memory,
//!   versions) is written next to it and summarised by `scripts/summarize_comparison.js`.
mod alloc;
mod cases;
mod jsonata_core;
mod jsonata_rust;
#[cfg(feature = "conformance-tests")]
mod ours;
mod subject;

#[path = "../../tests/common/deq.rs"]
#[allow(dead_code)]
mod deq;

use criterion::Criterion;
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;
use subject::Subject;

#[global_allocator]
static GLOBAL: alloc::Counting = alloc::Counting;

fn subjects() -> Vec<Box<dyn Subject>> {
    let mut v: Vec<Box<dyn Subject>> = Vec::new();
    #[cfg(feature = "conformance-tests")]
    v.push(Box::new(ours::Ours));
    v.push(Box::new(jsonata_core::JsonataCore));
    v.push(Box::new(jsonata_rust::JsonataRust));
    v
}

fn rustc_version() -> String {
    std::process::Command::new("rustc")
        .arg("-V")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn main() {
    // Deeply recursive cases (tail-recursion) can need more than the 1 MB default main stack.
    let h = std::thread::Builder::new().stack_size(256 << 20).spawn(real_main).unwrap();
    h.join().unwrap();
}

fn real_main() {
    std::panic::set_hook(Box::new(|_| {}));
    let fast = std::env::var("J2R_BENCH_FAST").map_or(false, |v| v == "1");
    let memory_only = std::env::var("J2R_BENCH_MEMORY_ONLY").map_or(false, |v| v == "1");
    let only: Vec<String> =
        std::env::var("J2R_BENCH_CASES").map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default();

    let all_cases = cases::load_cases();
    let selected: Vec<&cases::Case> =
        all_cases.iter().filter(|c| only.is_empty() || only.iter().any(|o| c.id.contains(o.as_str()))).collect();
    // J2R_BENCH_SKIP=jsonata,...: leave these subjects out (the `jsonata` 0.0.0 crate never frees its
    // arena and can exhaust memory on the large cases); the meta file lists what was skipped.
    let skip: Vec<String> =
        std::env::var("J2R_BENCH_SKIP").map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default();
    let subjects: Vec<Box<dyn Subject>> =
        subjects().into_iter().filter(|s| !skip.iter().any(|k| k == s.name())).collect();

    let mut criterion = if fast {
        Criterion::default()
            .warm_up_time(Duration::from_millis(100))
            .measurement_time(Duration::from_millis(300))
            .sample_size(10)
    } else {
        Criterion::default()
            .warm_up_time(Duration::from_millis(500))
            .measurement_time(Duration::from_secs(2))
            .sample_size(30)
    }
    .configure_from_args();

    println!("== jsonata2rust comparison benchmark ==");
    println!("rustc: {}", rustc_version());
    println!(
        "crates: jsonata 0.0.0 (johanventer/jsonata-rust), jsonata-core 2.3.4, criterion 0.8.2{}",
        if cfg!(feature = "conformance-tests") { ", jsonata2rust (feature conformance-tests)" } else { "" }
    );
    println!("os/arch: {}/{}", std::env::consts::OS, std::env::consts::ARCH);
    println!(
        "cases: {}   subjects: {}",
        selected.len(),
        subjects.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ")
    );

    let mut excluded: Vec<Value> = Vec::new();
    let mut memory: Vec<Value> = Vec::new();
    let mut ran: Vec<Value> = Vec::new();

    for case in &selected {
        let mut ok_subjects: Vec<&Box<dyn Subject>> = Vec::new();
        for s in &subjects {
            // Same answer first.
            let res = catch_unwind(AssertUnwindSafe(|| s.answer(case)));
            let verdict: Result<(), String> = match res {
                Err(p) => Err(format!("panic: {}", panic_text(p))),
                Ok(Err(e)) => Err(format!("error: {}", clip(&e))),
                Ok(Ok(text)) => {
                    let got: Option<Value> = text.as_deref().map(|t| serde_json::from_str(t).unwrap_or(Value::Null));
                    let same = match (&got, &case.expected) {
                        (None, None) => true,
                        (Some(g), Some(e)) => deq::deep_eq(g, e),
                        _ => false,
                    };
                    if same {
                        Ok(())
                    } else {
                        Err(format!("different output: {}", clip(text.as_deref().unwrap_or("undefined"))))
                    }
                }
            };
            match verdict {
                Ok(()) => ok_subjects.push(s),
                Err(reason) => {
                    println!("EXCLUDED {} / {}: {}", s.name(), case.id, reason);
                    excluded.push(json!({"subject": s.name(), "case": case.id, "reason": reason}));
                }
            }
        }
        for s in &ok_subjects {
            match catch_unwind(AssertUnwindSafe(|| s.memory(case))) {
                Ok(Ok(m)) => memory.push(json!({
                    "subject": s.name(), "case": case.id,
                    "compile_retained": m.compile_retained, "input_retained": m.input_retained, "peak": m.peak,
                })),
                Ok(Err(e)) => println!("memory probe failed for {} / {}: {}", s.name(), case.id, e),
                Err(_) => println!("memory probe panicked for {} / {}", s.name(), case.id),
            }
            ran.push(json!({"subject": s.name(), "case": case.id}));
        }
        if !memory_only {
            let mut g = criterion.benchmark_group(case.group_name());
            for s in &ok_subjects {
                s.bench(&mut g, case);
            }
            g.finish();
        }
    }

    let meta = json!({
        "date": chrono_like_date(),
        "rustc": rustc_version(),
        "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
        "crates": {"jsonata": "0.0.0", "jsonata-core": "2.3.4", "criterion": "0.8.2"},
        "profile": "bench (release, lto=fat, codegen-units=1)",
        "ours_enabled": cfg!(feature = "conformance-tests"),
        "fast_mode": fast,
        "skipped_subjects": skip,
        "notes": subjects.iter().map(|s| (s.name().to_string(), Value::String(s.notes().to_string()))).collect::<serde_json::Map<_, _>>(),
        "cases": selected.iter().map(|c| json!({"id": c.id, "group": c.group, "desc": c.desc, "input_bytes": c.input_bytes.len()})).collect::<Vec<_>>(),
        "excluded": excluded,
        "memory": memory,
        "ran": ran,
    });
    let out = std::env::var("J2R_META_OUT")
        .unwrap_or_else(|_| format!("{}/target/criterion/comparison_meta.json", env!("CARGO_MANIFEST_DIR")));
    if let Some(d) = std::path::Path::new(&out).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&out, serde_json::to_string_pretty(&meta).unwrap()).unwrap();
    println!("metadata: {out}");
    println!("excluded: {}", meta["excluded"].as_array().unwrap().len());
    if !memory_only {
        criterion.final_summary();
    }
}

fn chrono_like_date() -> String {
    // No chrono dependency: seconds since the epoch are enough to date a run; the summariser adds the calendar date.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("unix:{secs}")
}

fn panic_text(p: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".into()
    }
}

fn clip(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.as_str();
    if s.chars().count() > 120 {
        format!("{}...", s.chars().take(120).collect::<String>())
    } else {
        s.to_string()
    }
}
