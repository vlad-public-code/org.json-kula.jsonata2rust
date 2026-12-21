//! `jsonata` 0.0.0 (johanventer/jsonata-rust). Input is JSON *text*, parsed by the crate's own
//! JSONata parser at every evaluation, and every value lives in a bumpalo arena that is never
//! freed until the arena is dropped.
//!
//! Timed modes
//! * `eval`: a replica of `JsonAta::evaluate_timeboxed` minus the input parse: the input text is
//!   parsed once into an arena value outside the timed region and the rest of what `evaluate` does
//!   (bind `$` and the built-ins, parse the chain helper, evaluate) is timed. The crate offers no
//!   public pre-parsed-input entry point, so this is the closest "evaluation only" figure; it uses
//!   only the crate's public items.
//! * `e2e`: the public API unchanged, `evaluate(Some(json_text))` then `serialize(false)`.
//! * `compile`: `JsonAta::new`.
//!
//! The arena would grow without bound over millions of iterations, so each batch of `CHUNK`
//! evaluations gets a fresh arena and a freshly compiled expression created OUTSIDE the timed region.
use crate::alloc;
use crate::cases::Case;
use crate::subject::{Mem, Subject};
use bumpalo::Bump;
use criterion::{measurement::WallTime, BenchmarkGroup};
use jsonata_rust::ast::Ast;
use jsonata_rust::evaluator::Evaluator;
use jsonata_rust::frame::Frame;
use jsonata_rust::functions::*;
use jsonata_rust::parser;
use jsonata_rust::value::ArrayFlags;
use jsonata_rust::{JsonAta, Value};
use std::hint::black_box;
use std::time::{Duration, Instant};

pub struct JsonataRust;

const CHUNK: u64 = 32;

const CHAIN: &str = "function($f, $g) { function($x){ $g($f($x)) } }";

/// Parse the JSON text with the crate's own parser, as `evaluate` does at the start.
fn parse_input<'a>(arena: &'a Bump, text: &str) -> &'a Value<'a> {
    let ast = parser::parse(text).expect("input parses");
    let ev = Evaluator::new(None, arena, None, None);
    let v = ev.evaluate(&ast, Value::undefined(), &Frame::new()).expect("input evaluates");
    if v.is_array() {
        Value::wrap_in_array(arena, v, ArrayFlags::WRAPPED)
    } else {
        v
    }
}

/// What `JsonAta::evaluate_timeboxed` does after the input has been parsed.
fn evaluate_prepared<'a>(
    arena: &'a Bump,
    ast: &Ast,
    input: &'a Value<'a>,
) -> Result<&'a Value<'a>, jsonata_rust::Error> {
    let frame = Frame::new();
    macro_rules! bind_native {
        ($name:literal, $arity:literal, $fn:ident) => {
            frame.bind($name, Value::nativefn(arena, $name, $arity, $fn));
        };
    }
    frame.bind("$", input);
    bind_native!("abs", 1, fn_abs);
    bind_native!("append", 2, fn_append);
    bind_native!("assert", 2, fn_assert);
    bind_native!("boolean", 1, fn_boolean);
    bind_native!("ceil", 1, fn_ceil);
    bind_native!("count", 1, fn_count);
    bind_native!("error", 1, fn_error);
    bind_native!("exists", 1, fn_exists);
    bind_native!("filter", 2, fn_filter);
    bind_native!("floor", 1, fn_floor);
    bind_native!("length", 1, fn_length);
    bind_native!("lookup", 2, fn_lookup);
    bind_native!("lowercase", 1, fn_lowercase);
    bind_native!("max", 1, fn_max);
    bind_native!("min", 1, fn_min);
    bind_native!("not", 1, fn_not);
    bind_native!("number", 1, fn_number);
    bind_native!("power", 2, fn_power);
    bind_native!("reverse", 1, fn_reverse);
    bind_native!("string", 1, fn_string);
    bind_native!("sqrt", 1, fn_sqrt);
    bind_native!("substring", 3, fn_substring);
    bind_native!("sum", 1, fn_sum);
    bind_native!("uppercase", 1, fn_uppercase);
    let chain_ast = Some(parser::parse(CHAIN)?);
    Evaluator::new(chain_ast, arena, None, None).evaluate(ast, input, &frame)
}

fn run_text(expr: &str, input: &str) -> Result<Option<String>, String> {
    let arena = Bump::new();
    let ja = JsonAta::new(expr, &arena).map_err(|e| e.to_string())?;
    let v = ja.evaluate(Some(input)).map_err(|e| e.to_string())?;
    Ok(if v.is_undefined() { None } else { Some(v.serialize(false)) })
}

impl Subject for JsonataRust {
    fn name(&self) -> &'static str {
        "jsonata"
    }
    fn notes(&self) -> &'static str {
        "eval = evaluate minus input parse (replica of evaluate_timeboxed); e2e = evaluate(Some(text)) + serialize; arena recreated every 32 evaluations outside the timed region"
    }

    fn answer(&self, case: &Case) -> Result<Option<String>, String> {
        run_text(&case.expr, case.input_str())
    }

    fn bench(&self, g: &mut BenchmarkGroup<'_, WallTime>, case: &Case) {
        let expr = case.expr.as_str();
        let text = case.input_str();
        g.bench_function("jsonata.eval", |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                let mut left = iters;
                while left > 0 {
                    let k = left.min(CHUNK);
                    left -= k;
                    let arena = Bump::new();
                    let ja = JsonAta::new(expr, &arena).unwrap();
                    let input = parse_input(&arena, text);
                    let t = Instant::now();
                    for _ in 0..k {
                        black_box(evaluate_prepared(&arena, ja.ast(), input).unwrap());
                    }
                    total += t.elapsed();
                }
                total
            })
        });
        g.bench_function("jsonata.e2e", |b| {
            let bytes = &case.input_bytes;
            let mut out: Vec<u8> = Vec::with_capacity(1 << 16);
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                let mut left = iters;
                while left > 0 {
                    let k = left.min(CHUNK);
                    left -= k;
                    let arena = Bump::new();
                    let ja = JsonAta::new(expr, &arena).unwrap();
                    let t = Instant::now();
                    for _ in 0..k {
                        let s = std::str::from_utf8(bytes).unwrap();
                        let v = ja.evaluate(Some(s)).unwrap();
                        out.clear();
                        out.extend_from_slice(v.serialize(false).as_bytes());
                        black_box(&out);
                    }
                    total += t.elapsed();
                }
                total
            })
        });
        g.bench_function("jsonata.compile", |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    let arena = Bump::new();
                    let t = Instant::now();
                    let ja = JsonAta::new(expr, &arena).unwrap();
                    black_box(&ja);
                    total += t.elapsed();
                    drop(ja);
                }
                total
            })
        });
    }

    fn memory(&self, case: &Case) -> Result<Mem, String> {
        // The arena is the only owner of values, so "retained" = what the arena holds.
        let mut mem = Mem::default();
        alloc::start();
        let arena = Bump::new();
        let ja = JsonAta::new(&case.expr, &arena).map_err(|e| e.to_string())?;
        mem.compile_retained = alloc::current();
        let r = ja.evaluate(Some(case.input_str())).map_err(|e| e.to_string());
        let _ = r.map(|v| v.serialize(false));
        mem.peak = alloc::peak();
        mem.input_retained = None; // input parse is part of evaluate(); not separable
        alloc::stop();
        drop(ja);
        drop(arena);
        Ok(mem)
    }
}
