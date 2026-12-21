//! Quick perf harness for optimisation work (not the published comparison; that is the criterion bench).
//! usage: cargo run --release --example perf -- [filter] [--serde] [--slow]   (J2R_FAST=1 disables fast paths)
use jsonata2rust::{CompileOptions, Engine, Scratch};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = if args.iter().any(|a| a == "--expr") {
        String::new()
    } else {
        args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_default()
    };
    let serde = args.iter().any(|a| a == "--serde");
    let ab = args.iter().any(|a| a == "--ab");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures");
    let list: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    let engine = Engine::new();
    // --expr "<jsonata>" [--input items|orders|numbers|analytical]: ad-hoc expression
    let mut list = list;
    if let Some(i) = args.iter().position(|a| a == "--expr") {
        let input = args.iter().position(|a| a == "--input").map(|j| args[j + 1].clone()).unwrap_or("items".into());
        list = serde_json::json!([{ "id": format!("adhoc: {}", args[i + 1]), "input": input, "expr": args[i + 1] }]);
    }
    for c in list.as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        if !filter.is_empty() && !id.contains(&filter) {
            continue;
        }
        let expr = match c.get("expr_file").and_then(|v| v.as_str()) {
            Some(f) => std::fs::read_to_string(dir.join(f)).unwrap().replace("\r\n", "\n"),
            None => c["expr"].as_str().unwrap().to_string(),
        };
        let bytes = std::fs::read(dir.join("inputs").join(format!("{}.json", c["input"].as_str().unwrap()))).unwrap();
        let e = match engine.compile_with(&expr, CompileOptions::default()) {
            Ok(e) => e,
            Err(_) => {
                println!("{id:28} compile error");
                continue;
            }
        };
        let doc = engine.parse_json(&bytes).unwrap();
        let js: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let mut sc = Scratch::new();
        let r = engine.compile_reference(&expr).unwrap();
        let mut sc2 = Scratch::new();
        #[cfg(feature = "serde_json")]
        let mut run = || {
            if serde {
                e.evaluate_serde(&js, &mut sc).is_ok()
            } else {
                e.evaluate(&doc, &mut sc).is_ok()
            }
        };
        #[cfg(feature = "serde_json")]
        let mut run_ref = || {
            if serde {
                r.evaluate_serde(&js, &mut sc2).is_ok()
            } else {
                r.evaluate(&doc, &mut sc2).is_ok()
            }
        };
        #[cfg(not(feature = "serde_json"))]
        let (mut run, mut run_ref) = {
            let _ = (serde, &js);
            (|| e.evaluate(&doc, &mut sc).is_ok(), || r.evaluate(&doc, &mut sc2).is_ok())
        };
        if !run() {
            println!("{id:28} eval error");
            continue;
        }
        let mut best = f64::MAX;
        let mut best_ref = f64::MAX;
        let t0 = Instant::now();
        while t0.elapsed()
            < Duration::from_millis(std::env::var("J2R_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(600))
        {
            let mut n = 0u32;
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(15) {
                for _ in 0..4 {
                    run();
                }
                n += 4;
            }
            best = best.min(t.elapsed().as_secs_f64() / n as f64);
            if ab {
                let mut n = 0u32;
                let t = Instant::now();
                while t.elapsed() < Duration::from_millis(15) {
                    for _ in 0..4 {
                        run_ref();
                    }
                    n += 4;
                }
                best_ref = best_ref.min(t.elapsed().as_secs_f64() / n as f64);
            }
        }
        if ab {
            println!("{id:48} {:>10.1} us  ref {:>10.1} us  x{:.2}", best * 1e6, best_ref * 1e6, best_ref / best);
        } else {
            println!("{id:48} {:>10.1} us", best * 1e6);
        }
    }
}
