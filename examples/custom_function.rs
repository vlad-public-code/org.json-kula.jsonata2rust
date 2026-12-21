//! Native (Rust) functions callable from JSONata.
//!
//! Run with `cargo run --example custom_function`.
use jsonata2rust::api::Ctx;
use jsonata2rust::error::{JsonataError, Result};
use jsonata2rust::{Engine, Scratch, Value};

/// `$clamp(x, lo, hi)`: a numeric function. Arguments arrive already validated against the
/// signature, but the function still reports a proper JSONata error for impossible input.
fn clamp<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let n = |i: usize| args.get(i).and_then(|v| v.as_f64());
    match (n(0), n(1), n(2)) {
        (Some(x), Some(lo), Some(hi)) if lo <= hi => Ok(Value::Number(x.clamp(lo, hi))),
        (Some(_), Some(_), Some(_)) => Err(JsonataError::custom("X0001", 0, "$clamp: lo must not exceed hi").boxed()),
        _ => Ok(Value::Undefined),
    }
}

/// `$shout(s)`: builds a string in the evaluation arena (nothing is retained after the scratch
/// is reset).
fn shout<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    match args.first().and_then(|v| v.as_str()) {
        Some(s) => {
            let upper = s.to_uppercase();
            Ok(ctx.arena.str_concat(&[&upper, "!"]))
        }
        None => Ok(Value::Undefined),
    }
}

fn main() {
    let engine = Engine::new();
    // Register BEFORE compiling expressions that call the functions. The signature is optional
    // ("" = no validation). Registrations live for the life of the process (see the docs of
    // `Engine::register_function`), so register once at start-up.
    engine.register_function("clamp", "<nnn:n>", clamp).unwrap();
    engine.register_function("shout", "<s:s>", shout).unwrap();

    let expr = engine.compile("{ 'level': $clamp(level, 0, 10), 'msg': $shout(msg) }").unwrap();
    let doc = engine.parse_json(r#"{"level": 42, "msg": "hello"}"#).unwrap();
    let mut scratch = Scratch::new();
    println!("{}", expr.evaluate(&doc, &mut scratch).unwrap().to_json_string().unwrap());

    // Signature validation reports the standard JSONata error.
    let bad = engine.compile("$clamp('x', 0, 1)").unwrap();
    println!("signature error: {}", bad.evaluate(&doc, &mut scratch).unwrap_err().code);

    // Errors raised by the function propagate with their code.
    let bad = engine.compile("$clamp(1, 5, 2)").unwrap();
    println!("function error:  {}", bad.evaluate(&doc, &mut scratch).unwrap_err());
}
