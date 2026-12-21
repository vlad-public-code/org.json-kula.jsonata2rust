//! `jsonata-core` 2.3.4. Input is a `JValue` tree (`Rc`-based), parsed from JSON text with
//! `JValue::from_json_str` (simd-json when the default `simd` feature is on, as here).
//!
//! Timed modes
//! * `eval`: `Expression::evaluate(&JValue)` on a pre-parsed input (compiled once; the bytecode
//!   program is lowered lazily on the first evaluation, which happens before timing).
//! * `e2e`: `JValue::from_json_str` + `evaluate` + `to_json_string`.
//! * `ingest`, `serialise`, `compile` (= `Expression::compile`, i.e. parse only).
use crate::alloc;
use crate::cases::Case;
use crate::subject::{Mem, Subject};
use criterion::{measurement::WallTime, BenchmarkGroup};
use jsonata_core::value::JValue;
use jsonata_core::Expression;
use std::hint::black_box;

pub struct JsonataCore;

fn run(expr: &Expression, input: &JValue) -> Result<JValue, String> {
    expr.evaluate(input).map_err(|e| e.to_string())
}

impl Subject for JsonataCore {
    fn name(&self) -> &'static str {
        "jsonata-core"
    }
    fn notes(&self) -> &'static str {
        "Expression::compile once; eval = evaluate(&JValue); e2e = from_json_str + evaluate + to_json_string"
    }

    fn answer(&self, case: &Case) -> Result<Option<String>, String> {
        let expr = Expression::compile(&case.expr).map_err(|e| e.to_string())?;
        let input = JValue::from_json_str(case.input_str()).map_err(|e| e.to_string())?;
        let out = run(&expr, &input)?;
        if out.is_undefined() {
            return Ok(None);
        }
        out.to_json_string().map(Some).map_err(|e| e.to_string())
    }

    fn bench(&self, g: &mut BenchmarkGroup<'_, WallTime>, case: &Case) {
        let expr = Expression::compile(&case.expr).unwrap();
        let text = case.input_str();
        let input = JValue::from_json_str(text).unwrap();
        let result = run(&expr, &input).unwrap(); // also lowers the bytecode program
        g.bench_function("jsonata-core.eval", |b| b.iter(|| black_box(expr.evaluate(black_box(&input)).unwrap())));
        g.bench_function("jsonata-core.e2e", |b| {
            b.iter(|| {
                let i = JValue::from_json_str(black_box(std::str::from_utf8(&case.input_bytes).unwrap())).unwrap();
                let r = expr.evaluate(&i).unwrap();
                black_box(r.to_json_string().unwrap())
            })
        });
        g.bench_function("jsonata-core.ingest", |b| {
            b.iter(|| black_box(JValue::from_json_str(black_box(text)).unwrap()))
        });
        g.bench_function("jsonata-core.serialise", |b| {
            b.iter(|| black_box(black_box(&result).to_json_string().unwrap()))
        });
        g.bench_function("jsonata-core.compile", |b| {
            b.iter(|| black_box(Expression::compile(black_box(&case.expr)).unwrap()))
        });
    }

    fn memory(&self, case: &Case) -> Result<Mem, String> {
        let mut mem = Mem::default();
        alloc::start();
        let expr = Expression::compile(&case.expr).map_err(|e| e.to_string())?;
        mem.compile_retained = alloc::current();
        let c0 = alloc::current();
        let input = JValue::from_json_str(case.input_str()).map_err(|e| e.to_string())?;
        mem.input_retained = Some(alloc::current() - c0);
        let out = run(&expr, &input);
        if let Ok(v) = &out {
            let _ = v.to_json_string();
        }
        mem.peak = alloc::peak();
        alloc::stop();
        drop((out, input, expr));
        Ok(mem)
    }
}
