//! Interleaved timing of jsonata2rust (closures and Cranelift) against jsonata-core (eval-only,
//! `Document` input vs a pre-parsed `JValue`).
//!
//! usage: cargo run --release [--features cranelift] --example ratio -- [filter] [--no-core] [--jit] [--both]
//!   --no-core  time ours only
//!   --jit      compile ours with `with_cranelift(true)`
//!   --both     also time ours with `with_cranelift(true)` (interleaved), prints the with/without ratio
//! Env: J2R_MS = milliseconds of best-of batches per implementation and case (default 400).
//!
//! Before timing, both implementations must give the same JSON (compared as parsed values); a case
//! where jsonata-core disagrees or fails is listed and left out of the geometric mean.
use jsonata2rust::{CompileOptions, Engine, Scratch};
use std::time::{Duration, Instant};

/// Best-of timing of several implementations, interleaved in 10 ms batches round after round, so
/// machine drift hits every column alike. Returns seconds per call for each closure.
fn best_interleaved(fs: &mut [&mut dyn FnMut()], ms: u64) -> Vec<f64> {
    let mut best = vec![f64::MAX; fs.len()];
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(ms) {
        for (k, f) in fs.iter_mut().enumerate() {
            let mut n = 0u32;
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(10) {
                for _ in 0..4 {
                    f();
                }
                n += 4;
            }
            best[k] = best[k].min(t.elapsed().as_secs_f64() / n as f64);
        }
    }
    best
}

fn fmt(s: f64) -> String {
    if s >= 1e-3 {
        format!("{:.2} ms", s * 1e3)
    } else if s >= 1e-6 {
        format!("{:.1} us", s * 1e6)
    } else {
        format!("{:.0} ns", s * 1e9)
    }
}

/// The `n` smallest ratios, ascending, as `case 1.2x, ...`.
fn lowest(ratios: &[(String, f64)], n: usize) -> String {
    let mut v: Vec<&(String, f64)> = ratios.iter().collect();
    v.sort_by(|a, b| a.1.total_cmp(&b.1));
    v.iter().take(n).map(|(i, r)| format!("{i} {r:.1}x")).collect::<Vec<_>>().join(", ")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_default();
    let no_core = args.iter().any(|a| a == "--no-core");
    let jit = args.iter().any(|a| a == "--jit");
    let both = args.iter().any(|a| a == "--both");
    let ms: u64 = std::env::var("J2R_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures");
    let list: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    let engine = Engine::new();
    let opts = CompileOptions::default().with_cranelift(jit);
    let opts_jit = CompileOptions::default().with_cranelift(true);

    let mut ratios: Vec<(String, f64)> = Vec::new();
    let mut ratios_jit: Vec<(String, f64)> = Vec::new();
    let mut rows: Vec<serde_json::Value> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    println!(
        "{:34} {:>10} {:>10} {:>9} {:>10} {:>8}",
        "case",
        "ours",
        "core",
        "core/ours",
        if both { "ours+jit" } else { "" },
        if both { "jit gain" } else { "" }
    );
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
        let e = match engine.compile_with(&expr, opts) {
            Ok(e) => e,
            Err(err) => {
                println!("{id:34} compile error: {err}");
                continue;
            }
        };
        let doc = engine.parse_json(&bytes).unwrap();
        let mut sc = Scratch::new();
        let ours_json = match e.evaluate(&doc, &mut sc) {
            Ok(v) if v.is_undefined() => None,
            Ok(v) => Some(v.to_json_string().unwrap()),
            Err(err) => {
                println!("{id:34} eval error: {err}");
                continue;
            }
        };
        // everything is prepared first, then all implementations are timed together
        let ej = if both { Some(engine.compile_with(&expr, opts_jit).unwrap()) } else { None };
        let mut scj = Scratch::new();
        if let Some(ej) = &ej {
            let j = match ej.evaluate(&doc, &mut scj) {
                Ok(v) if v.is_undefined() => None,
                Ok(v) => Some(v.to_json_string().unwrap()),
                Err(err) => panic!("{id}: jit eval error {err}"),
            };
            if j != ours_json {
                println!("{id:34} JIT RESULT DIFFERS from closures");
                continue;
            }
        }
        use jsonata_core::value::JValue;
        let mut core_parts: Option<(jsonata_core::Expression, JValue)> = None;
        if !no_core {
            let text = std::str::from_utf8(&bytes).unwrap();
            let ce = jsonata_core::Expression::compile(&expr).unwrap();
            let input = JValue::from_json_str(text).unwrap();
            match ce.evaluate(&input) {
                Ok(out) => {
                    let core_json = if out.is_undefined() { None } else { Some(out.to_json_string().unwrap()) };
                    let same = match (&core_json, &ours_json) {
                        (None, None) => true,
                        (Some(a), Some(b)) => {
                            let a: Result<serde_json::Value, _> = serde_json::from_str(a);
                            let b: Result<serde_json::Value, _> = serde_json::from_str(b);
                            a.is_ok() && a.ok() == b.ok()
                        }
                        _ => false,
                    };
                    if same {
                        core_parts = Some((ce, input));
                    } else {
                        skipped.push(format!("{id} (different answer)"));
                    }
                }
                Err(_) => skipped.push(format!("{id} (jsonata-core error)")),
            }
        }
        let mut f_ours = || {
            std::hint::black_box(e.evaluate(&doc, &mut sc).is_ok());
        };
        let mut f_jit = || {
            if let Some(ej) = &ej {
                std::hint::black_box(ej.evaluate(&doc, &mut scj).is_ok());
            }
        };
        let mut f_core = || {
            if let Some((ce, input)) = &core_parts {
                std::hint::black_box(ce.evaluate(input).is_ok());
            }
        };
        let mut fs: Vec<&mut dyn FnMut()> = vec![&mut f_ours];
        let (mut ij, mut ic) = (None, None);
        if ej.is_some() {
            ij = Some(fs.len());
            fs.push(&mut f_jit);
        }
        if core_parts.is_some() {
            ic = Some(fs.len());
            fs.push(&mut f_core);
        }
        let times = best_interleaved(&mut fs, ms);
        let t_ours = times[0];
        let t_jit = ij.map(|k| times[k]);
        let t_core = ic.map(|k| times[k]);
        // with --both the headline ratio is the closure column (what the default build gives); the JIT column has its own ratio
        let ratio = t_core.map(|c| c / t_ours);
        let ratio_jit = t_core.zip(t_jit).map(|(c, j)| c / j);
        if let Some(r) = ratio_jit {
            ratios_jit.push((id.to_string(), r));
        }
        if let Some(r) = ratio {
            ratios.push((id.to_string(), r));
        }
        println!(
            "{id:34} {:>10} {:>10} {:>9} {:>10} {:>8}",
            fmt(t_ours),
            t_core.map_or("-".into(), fmt),
            ratio.map_or("-".into(), |r| format!("{r:.1}x")),
            t_jit.map_or(String::new(), fmt),
            t_jit.map_or(String::new(), |j| format!("{:.2}x", t_ours / j)),
        );
        rows.push(serde_json::json!({ "id": id, "ours_s": t_ours, "jit_s": t_jit, "core_s": t_core, "ratio": ratio }));
    }
    if !ratios.is_empty() {
        let g = (ratios.iter().map(|(_, r)| r.ln()).sum::<f64>() / ratios.len() as f64).exp();
        let fam: Vec<String> =
            ratios.iter().filter(|(i, _)| i.starts_with("family/")).map(|(i, r)| format!("{i} {r:.1}x")).collect();
        println!("\ngeomean over {} cases: {g:.2}x", ratios.len());
        println!("family: {}", fam.join(", "));
        println!("lowest ratios: {}", lowest(&ratios, 5));
        if !ratios_jit.is_empty() {
            let gj = (ratios_jit.iter().map(|(_, r)| r.ln()).sum::<f64>() / ratios_jit.len() as f64).exp();
            let famj: Vec<String> = ratios_jit
                .iter()
                .filter(|(i, _)| i.starts_with("family/"))
                .map(|(i, r)| format!("{i} {r:.1}x"))
                .collect();
            println!("with Cranelift: geomean {gj:.2}x   family: {}", famj.join(", "));
            println!("with Cranelift, lowest ratios: {}", lowest(&ratios_jit, 5));
        }
    }
    if !skipped.is_empty() {
        println!("excluded from the geomean: {}", skipped.join("; "));
    }
    if let Ok(out) = std::env::var("J2R_RATIO_OUT") {
        let _ = std::fs::write(out, serde_json::to_string_pretty(&rows).unwrap());
    }
}
