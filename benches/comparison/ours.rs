//! jsonata2rust (feature `conformance-tests`). Written against the SPEC section 4 API; adjust here if the final
//! signatures differ. Both input kinds are reported:
//! * `eval.doc`   `evaluate(&Document)`, input ingested outside the timed region
//! * `eval.serde` `evaluate_serde(&serde_json::Value)`, no ingest
//! * `e2e.doc`    `parse_json(bytes)` + evaluate + `write_json` into a reused buffer (bytes to bytes)
//! * `e2e.serde`  `serde_json::from_slice` + `evaluate_serde` + `write_json`
//! * `ingest`, `serialise`, `compile`
use crate::alloc;
use crate::cases::Case;
use crate::subject::{Mem, Subject};
use criterion::{measurement::WallTime, BenchmarkGroup};
use jsonata2rust::{Engine, Scratch};
use std::hint::black_box;

pub struct Ours;

impl Subject for Ours {
    fn name(&self) -> &'static str {
        "jsonata2rust"
    }
    fn notes(&self) -> &'static str {
        "compile once; Scratch reused across evaluations; write_json into a reused Vec"
    }

    fn answer(&self, case: &Case) -> Result<Option<String>, String> {
        let engine = Engine::new();
        let expr = engine.compile(&case.expr).map_err(|e| e.to_string())?;
        let doc = engine.parse_json(&case.input_bytes).map_err(|e| e.to_string())?;
        let mut scratch = Scratch::new();
        let out = expr.evaluate(&doc, &mut scratch).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        out.write_json(&mut buf).map_err(|e| e.to_string())?;
        // (an undefined result is assumed to be reported as an empty write; see SPEC open question)
        Ok(if buf.is_empty() { None } else { Some(String::from_utf8(buf).unwrap()) })
    }

    fn bench(&self, g: &mut BenchmarkGroup<'_, WallTime>, case: &Case) {
        let engine = Engine::new();
        let expr = engine.compile(&case.expr).unwrap();
        let doc = engine.parse_json(&case.input_bytes).unwrap();
        let json = case.input_json.clone();
        let mut scratch = Scratch::new();
        g.bench_function("jsonata2rust.eval.doc", |b| {
            b.iter(|| black_box(expr.evaluate(black_box(&doc), &mut scratch).unwrap().is_undefined()))
        });
        g.bench_function("jsonata2rust.eval.serde", |b| {
            b.iter(|| black_box(expr.evaluate_serde(black_box(&json), &mut scratch).unwrap().is_undefined()))
        });
        let mut buf: Vec<u8> = Vec::with_capacity(1 << 16);
        g.bench_function("jsonata2rust.e2e.doc", |b| {
            b.iter(|| {
                let d = engine.parse_json(black_box(&case.input_bytes)).unwrap();
                let out = expr.evaluate(&d, &mut scratch).unwrap();
                buf.clear();
                out.write_json(&mut buf).unwrap();
                black_box(&buf);
            })
        });
        g.bench_function("jsonata2rust.e2e.serde", |b| {
            b.iter(|| {
                let j: serde_json::Value = serde_json::from_slice(black_box(&case.input_bytes)).unwrap();
                let out = expr.evaluate_serde(&j, &mut scratch).unwrap();
                buf.clear();
                out.write_json(&mut buf).unwrap();
                black_box(&buf);
            })
        });
        g.bench_function("jsonata2rust.ingest", |b| {
            b.iter(|| black_box(engine.parse_json(black_box(&case.input_bytes)).unwrap()))
        });
        g.bench_function("jsonata2rust.serialise", |b| {
            let out = expr.evaluate(&doc, &mut scratch).unwrap();
            b.iter(|| {
                buf.clear();
                black_box(&out).write_json(&mut buf).unwrap();
                black_box(&buf);
            })
        });
        g.bench_function("jsonata2rust.compile", |b| {
            b.iter(|| black_box(engine.compile(black_box(&case.expr)).unwrap()))
        });
    }

    fn memory(&self, case: &Case) -> Result<Mem, String> {
        let mut mem = Mem::default();
        alloc::start();
        let engine = Engine::new();
        let expr = engine.compile(&case.expr).map_err(|e| e.to_string())?;
        mem.compile_retained = alloc::current();
        let c0 = alloc::current();
        let doc = engine.parse_json(&case.input_bytes).map_err(|e| e.to_string())?;
        mem.input_retained = Some(alloc::current() - c0);
        let mut scratch = Scratch::new();
        let out = expr.evaluate(&doc, &mut scratch).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        out.write_json(&mut buf).map_err(|e| e.to_string())?;
        mem.peak = alloc::peak();
        alloc::stop();
        Ok(mem)
    }
}
